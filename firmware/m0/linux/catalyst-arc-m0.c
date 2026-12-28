// SPDX-License-Identifier: GPL-2.0-only
/*
 * Catalyst Arc: load and start the RK3506 Cortex-M0 firmware.
 *
 * At probe this driver
 *   1. holds the M0 in reset and turns on the clocks it needs (the time-base
 *      timer at the rate the DT assigns, 24 MHz);
 *   2. loads /lib/firmware/catalyst/arc-m0.bin and checks it: exact size,
 *      image record, ABI version, addresses, CRC-32. Anything wrong and the
 *      M0 stays in reset: it never runs an image we did not validate;
 *   3. clears the status page and writes the clock rates into it, copies the
 *      image to SRAM 0xfff84000 and reads it back;
 *   4. asks OP-TEE (SIP_MCU_CFG, CODE_START_ADDR) to map the M0's address 0
 *      onto that SRAM and checks the answer, as Rockchip's U-Boot does;
 *   5. releases the M0 and waits for it to write its status page.
 *
 * The M0 then talks to Linux over the existing rockchip,rpmsg device (an
 * endpoint "rpmsg-raw", so rpmsg_char makes /dev/rpmsgN). This driver only
 * exposes the status page in sysfs (state, status, log) and an experimental
 * restart (reset line only: the image stays in SRAM).
 *
 * The register values of steps 4/5 are the ones Rockchip's U-Boot uses for
 * the same job (fit_standalone_release on RK3506); see firmware/m0/README.md.
 * The driver cannot be unbound or unloaded: once OP-TEE has remapped the
 * SRAM it is not safe to load a new image until the next reboot.
 */
#include <linux/clk.h>
#include <linux/crc32.h>
#include <linux/delay.h>
#include <linux/firmware.h>
#include <linux/io.h>
#include <linux/iopoll.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/platform_device.h>
#include <linux/slab.h>
#include <linux/rockchip/rockchip_sip.h>
#include <asm/unaligned.h>

#include "catalyst_m0_abi.h"

/* PMU_INT_MASK_CON: bit 2 = M0 out of reset, bit 1 = M0 interrupts masked
 * (write-masked in the upper half). */
#define PMU_M0_HOLD       0x00060002u
#define PMU_M0_RELEASE    0x00060004u
#define PMU_M0_RELEASED   BIT(2)
/* CRU_GATE_CON05: ungate bits 10 (hclk_m0) and 11 (an M0 clock Linux's
 * clock driver does not model), as U-Boot does. */
#define CRU_GATE5_M0_ON   0x0c000000u
/* GRF_SOC_CON36: the M0 SysTick calibration word U-Boot writes. */
#define GRF_M0_STCALIB    0x0bcd3d80u

#define BOOT_WAIT_MS      500

static bool force_load;
module_param(force_load, bool, 0444);
MODULE_PARM_DESC(force_load, "load even if the M0 already looks released (PMU bit 2 set at probe)");

struct arc_m0 {
	struct device *dev;
	void __iomem *tcm;
	struct catm0_status __iomem *st;
	void __iomem *pmu, *cru_gate, *grf_calib;
	phys_addr_t tcm_phys, st_phys;
	struct clk_bulk_data *clks;
	int nclks;
	const char *fw_name;
	struct mutex lock;
	bool started;
};

static const char *state_name(u32 s)
{
	switch (s) {
	case 0: return "off";
	case CATM0_ST_BOOT: return "boot";
	case CATM0_ST_WAIT_LINK: return "waiting-for-rpmsg";
	case CATM0_ST_LINKED: return "linked";
	case CATM0_ST_ACQUIRING: return "acquiring";
	case CATM0_ST_STALLED: return "stalled";
	case CATM0_ST_FAULT: return "fault";
	default: return "unknown";
	}
}

static void __iomem *map_reg(struct arc_m0 *m, const char *name, size_t min,
			     phys_addr_t *phys)
{
	struct platform_device *pdev = to_platform_device(m->dev);
	struct resource *r = platform_get_resource_byname(pdev, IORESOURCE_MEM, name);
	void __iomem *p;

	if (!r || resource_size(r) < min) {
		dev_err(m->dev, "reg \"%s\" missing or smaller than %zu bytes\n", name, min);
		return IOMEM_ERR_PTR(-EINVAL);
	}
	/* Not devm_ioremap_resource(): these sit inside regions other drivers
	 * (CRU, GRF, PMU, rpmsg) already describe; we only touch our words. */
	p = devm_ioremap(m->dev, r->start, resource_size(r));
	if (!p)
		return IOMEM_ERR_PTR(-ENOMEM);
	if (phys)
		*phys = r->start;
	return p;
}

static int check_image(struct arc_m0 *m, const struct firmware *fw)
{
	struct catm0_image_info info;
	u8 *copy;
	u32 crc;

	if (fw->size != CATM0_TCM_SIZE) {
		dev_err(m->dev, "%s: %zu bytes, expected %u\n", m->fw_name, fw->size, CATM0_TCM_SIZE);
		return -EINVAL;
	}
	memcpy(&info, fw->data + CATM0_IMAGE_INFO_OFFSET, sizeof(info));
	if (le32_to_cpu(info.magic) != CATM0_IMAGE_MAGIC ||
	    le32_to_cpu(info.abi) != CATM0_ABI_VERSION ||
	    le32_to_cpu(info.image_size) != CATM0_TCM_SIZE) {
		dev_err(m->dev, "%s: not a Catalyst Arc M0 image of ABI %u\n",
			m->fw_name, CATM0_ABI_VERSION);
		return -EINVAL;
	}
	if (le32_to_cpu(info.status_phys) != m->st_phys ||
	    le32_to_cpu(info.shmem_phys) != CATM0_SHMEM_PHYS ||
	    le32_to_cpu(info.link_id) != CATM0_RPMSG_LINK_ID) {
		dev_err(m->dev, "%s: built for status page %#x / vrings %#x / link %u, this board has %pa / %#x / %u\n",
			m->fw_name, le32_to_cpu(info.status_phys), le32_to_cpu(info.shmem_phys),
			le32_to_cpu(info.link_id), &m->st_phys, CATM0_SHMEM_PHYS, CATM0_RPMSG_LINK_ID);
		return -EINVAL;
	}
	copy = kmemdup(fw->data, fw->size, GFP_KERNEL);
	if (!copy)
		return -ENOMEM;
	memset(copy + CATM0_IMAGE_INFO_OFFSET + offsetof(struct catm0_image_info, crc32), 0, 4);
	crc = crc32_le(~0u, copy, fw->size) ^ ~0u;
	kfree(copy);
	if (crc != le32_to_cpu(info.crc32)) {
		dev_err(m->dev, "%s: CRC-32 %08x, image says %08x\n", m->fw_name, crc,
			le32_to_cpu(info.crc32));
		return -EINVAL;
	}
	info.build_id[sizeof(info.build_id) - 1] = 0;
	dev_info(m->dev, "%s: \"%s\", version %u.%u.%u, crc %08x\n", m->fw_name, info.build_id,
		 (le32_to_cpu(info.fw_version) >> 16) & 0xff, (le32_to_cpu(info.fw_version) >> 8) & 0xff,
		 le32_to_cpu(info.fw_version) & 0xff, crc);
	return 0;
}

static void status_prepare(struct arc_m0 *m)
{
	struct clk *timer = NULL, *hclk = NULL;
	int i;

	for (i = 0; i < m->nclks; i++) {
		if (!m->clks[i].id)
			continue;
		if (!strcmp(m->clks[i].id, "timer"))
			timer = m->clks[i].clk;
		else if (!strcmp(m->clks[i].id, "hclk"))
			hclk = m->clks[i].clk;
	}
	memset_io(m->st, 0, CATM0_STATUS_SIZE);
	writel(timer ? (u32)clk_get_rate(timer) : 0, &m->st->timer_hz);
	writel(hclk ? (u32)clk_get_rate(hclk) : 0, &m->st->hclk_hz);
	wmb();
}

/* Release the M0 and wait for it to say hello in the status page. */
static int release_and_wait(struct arc_m0 *m)
{
	u32 magic;
	int ret;

	writel(PMU_M0_RELEASE, m->pmu);
	ret = readl_poll_timeout(&m->st->magic, magic, magic == CATM0_STATUS_MAGIC,
				 1000, BOOT_WAIT_MS * 1000);
	if (ret) {
		dev_err(m->dev, "M0 released but silent after %d ms (status page untouched): "
			"is it running? is DDR at %pa reachable from it?\n", BOOT_WAIT_MS, &m->st_phys);
		return ret;
	}
	msleep(20);
	dev_info(m->dev, "M0 running: state %s, core %u Hz, timer %u Hz\n",
		 state_name(readl(&m->st->state)), readl(&m->st->core_hz), readl(&m->st->timer_hz));
	return 0;
}

static int load_and_start(struct arc_m0 *m)
{
	const struct firmware *fw;
	u32 i;
	int ret;

	ret = request_firmware(&fw, m->fw_name, m->dev);
	if (ret) {
		dev_warn(m->dev, "no firmware %s (%d): the M0 stays in reset\n", m->fw_name, ret);
		return ret;
	}
	ret = check_image(m, fw);
	if (ret)
		goto out;

	writel(PMU_M0_HOLD, m->pmu);
	status_prepare(m);
	memcpy_toio(m->tcm, fw->data, fw->size);
	for (i = 0; i < fw->size; i += 4) {
		if (readl(m->tcm + i) != get_unaligned_le32(fw->data + i)) {
			dev_err(m->dev, "SRAM readback differs at +%#x: the M0 stays in reset\n", i);
			ret = -EIO;
			goto out;
		}
	}
	writel(CRU_GATE5_M0_ON, m->cru_gate);
	writel(GRF_M0_STCALIB, m->grf_calib);
	ret = sip_smc_mcu_config(RK_SIP_CFG_BUSMCU_0_ID, CONFIG_MCU_CODE_START_ADDR, m->tcm_phys);
	if (ret) {
		dev_err(m->dev, "OP-TEE refused to map the M0 code address (SIP_MCU_CFG -> %d): "
			"the M0 stays in reset\n", ret);
		ret = -EIO;
		goto out;
	}
	m->started = true;
	ret = release_and_wait(m);
out:
	release_firmware(fw);
	return ret;
}

/* ---- sysfs --------------------------------------------------------------- */

static ssize_t state_show(struct device *dev, struct device_attribute *a, char *buf)
{
	struct arc_m0 *m = dev_get_drvdata(dev);

	if (readl(&m->st->magic) != CATM0_STATUS_MAGIC)
		return sysfs_emit(buf, "%s\n", m->started ? "silent" : "off");
	return sysfs_emit(buf, "%s\n", state_name(readl(&m->st->state)));
}
static DEVICE_ATTR_RO(state);

static ssize_t status_show(struct device *dev, struct device_attribute *a, char *buf)
{
	struct arc_m0 *m = dev_get_drvdata(dev);
	struct catm0_status __iomem *s = m->st;
	u32 v = readl(&s->fw_version);

	return sysfs_emit(buf,
		"magic %08x\nstate %s\nfw_version %u.%u.%u\nheartbeat %u\nuptime_ms %u\n"
		"core_hz %u\ntimer_hz %u\nlink_ups %u\nrx_frames %u\nrx_bad %u\n"
		"tx_frames %u\ntx_dropped %u\nenc_illegal %u\ncpu_load_pct %u\n"
		"cycle_max_us %u\nlate_cycles %u\na7_addr %u\n"
		"fault_count %u\nfault_pc %08x\nfault_lr %08x\nfault_psr %08x\nfault_ipsr %u\n",
		readl(&s->magic), state_name(readl(&s->state)),
		(v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff,
		readl(&s->heartbeat), readl(&s->uptime_ms), readl(&s->core_hz),
		readl(&s->timer_hz), readl(&s->link_ups), readl(&s->rx_frames),
		readl(&s->rx_bad), readl(&s->tx_frames), readl(&s->tx_dropped),
		readl(&s->enc_illegal), readl(&s->cpu_load_pct), readl(&s->cycle_max_us),
		readl(&s->late_cycles), readl(&s->a7_addr), readl(&s->fault_count),
		readl(&s->fault_pc), readl(&s->fault_lr), readl(&s->fault_psr),
		readl(&s->fault_ipsr));
}
static DEVICE_ATTR_RO(status);

/* The firmware's log ring, oldest first (at most one page). */
static ssize_t log_show(struct device *dev, struct device_attribute *a, char *buf)
{
	struct arc_m0 *m = dev_get_drvdata(dev);
	u32 head = readl(&m->st->log_head), n, start, i;

	if (readl(&m->st->magic) != CATM0_STATUS_MAGIC)
		return 0;
	n = min_t(u32, head, CATM0_LOG_SIZE);
	n = min_t(u32, n, PAGE_SIZE - 1);
	start = head - n;
	for (i = 0; i < n; i++)
		buf[i] = readb(&m->st->log[(start + i) % CATM0_LOG_SIZE]);
	return n;
}
static DEVICE_ATTR_RO(log);

/* Experimental: pulse the M0's reset line. The image stays in SRAM and
 * restores its own .data at reset, so this restarts the same firmware. */
static ssize_t restart_store(struct device *dev, struct device_attribute *a,
			     const char *buf, size_t len)
{
	struct arc_m0 *m = dev_get_drvdata(dev);
	int ret;

	if (!sysfs_streq(buf, "1"))
		return -EINVAL;
	mutex_lock(&m->lock);
	if (!m->started) {
		mutex_unlock(&m->lock);
		return -ENODEV;
	}
	writel(PMU_M0_HOLD, m->pmu);
	udelay(10);
	status_prepare(m);
	ret = release_and_wait(m);
	mutex_unlock(&m->lock);
	return ret ? ret : len;
}
static DEVICE_ATTR_WO(restart);

static struct attribute *arc_m0_attrs[] = {
	&dev_attr_state.attr,
	&dev_attr_status.attr,
	&dev_attr_log.attr,
	&dev_attr_restart.attr,
	NULL,
};
ATTRIBUTE_GROUPS(arc_m0);

/* ---- probe --------------------------------------------------------------- */

static int arc_m0_probe(struct platform_device *pdev)
{
	struct device *dev = &pdev->dev;
	struct arc_m0 *m;
	int ret;

	m = devm_kzalloc(dev, sizeof(*m), GFP_KERNEL);
	if (!m)
		return -ENOMEM;
	m->dev = dev;
	mutex_init(&m->lock);
	platform_set_drvdata(pdev, m);
	if (of_property_read_string(dev->of_node, "firmware-name", &m->fw_name))
		m->fw_name = "catalyst/arc-m0.bin";

	m->tcm = map_reg(m, "tcm", CATM0_TCM_SIZE, &m->tcm_phys);
	m->st = map_reg(m, "status", CATM0_STATUS_SIZE, &m->st_phys);
	m->pmu = map_reg(m, "pmu", 4, NULL);
	m->cru_gate = map_reg(m, "cru-gate", 4, NULL);
	m->grf_calib = map_reg(m, "grf-calib", 4, NULL);
	if (IS_ERR(m->tcm) || IS_ERR(m->st) || IS_ERR(m->pmu) || IS_ERR(m->cru_gate) ||
	    IS_ERR(m->grf_calib))
		return -EINVAL;
	if (m->tcm_phys != CATM0_TCM_PHYS || m->st_phys != CATM0_STATUS_PHYS) {
		dev_err(dev, "tcm/status at %pa/%pa, the firmware ABI says %#x/%#x\n",
			&m->tcm_phys, &m->st_phys, CATM0_TCM_PHYS, CATM0_STATUS_PHYS);
		return -EINVAL;
	}

	ret = clk_bulk_get_all(dev, &m->clks);
	if (ret < 0)
		return dev_err_probe(dev, ret, "clocks\n");
	m->nclks = ret;
	ret = clk_bulk_prepare_enable(m->nclks, m->clks);
	if (ret) {
		clk_bulk_put_all(m->nclks, m->clks);
		return dev_err_probe(dev, ret, "enabling clocks\n");
	}

	BUILD_BUG_ON(sizeof(struct catm0_status) != CATM0_STATUS_SIZE);
	BUILD_BUG_ON(sizeof(struct catm0_image_info) != 64);
	if ((readl(m->pmu) & PMU_M0_RELEASED) && !force_load) {
		/* Someone (the boot loader) already started the M0 this boot.
		 * Its SRAM may already be remapped: do not touch it. */
		m->started = true;
		dev_warn(dev, "M0 already out of reset: not loading, only reporting its status\n");
		return 0;
	}
	writel(PMU_M0_HOLD, m->pmu);
	/* A missing or bad image is not a probe failure: the device stays bound
	 * so sysfs shows "off", and the M0 stays in reset. */
	load_and_start(m);
	return 0;
}

static const struct of_device_id arc_m0_of_match[] = {
	{ .compatible = "catalyst,arc-m0" },
	{ }
};
MODULE_DEVICE_TABLE(of, arc_m0_of_match);

static struct platform_driver arc_m0_driver = {
	.probe = arc_m0_probe,
	.driver = {
		.name = "catalyst-arc-m0",
		.of_match_table = arc_m0_of_match,
		.dev_groups = arc_m0_groups,
		.suppress_bind_attrs = true,
	},
};

/* No module_exit: once started the M0 must not lose its clocks, and its SRAM
 * cannot be reloaded until the next reboot. */
static int __init arc_m0_init(void)
{
	return platform_driver_register(&arc_m0_driver);
}
module_init(arc_m0_init);

MODULE_DESCRIPTION("Catalyst Arc Cortex-M0 firmware loader");
MODULE_LICENSE("GPL");
MODULE_FIRMWARE("catalyst/arc-m0.bin");
