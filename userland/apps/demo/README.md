# catalyst-demo — 板子自我展示(性能 + 传感器,发布到 NetworkTables)

把这块 RK3506 板子的性能(benchmark)和传感器(融合位姿)实时发布到
NetworkTables,你在 AdvantageScope / Shuffleboard / FrcCatalyst 里直接看。

## 为什么是"NT 输出"而不是"GPU 渲染"

这块板(RK3506G2)**没有 GPU、没有显示器**(headless 传感器板,
`CONFIG_DRM is not set`)。所以"渲染"就是 NetworkTables 流本身 + 它喂给
AdvantageScope/仪表盘的画面;重活(向量运算)用 **NEON SIMD** 在三颗 A7 上跑。

## 怎么跑

镜像里开机自启 (`/etc/init.d/catalyst-demo`, 在 `catalyst-nt-web` 之后), 发布到板子
自己的 NT 服务器 `127.0.0.1:5810`, 打开 `http://<arc>:5806/` 就能看到。设置在
`/data/catalyst/demo.conf` (例子 `/etc/catalyst/demo.conf.example`)。

```sh
# 默认连本机 NT 服务器 (127.0.0.1:5810, 即 catalyst-nt-web)
catalyst-demo

# 或连机器人上的 NT 服务器; 端口不写就是 5810
catalyst-demo 10.58.5.2

# benchmark: 启动 30 s 后第一次, 之后每 600 s 一次 (0 = 只跑一次)
catalyst-demo --bench-after 30 --bench-every 600
```

连不上服务器不会退出: 每 5 秒重试, 断了也会自己重连, 并把上一轮 benchmark 结果重发。

## 发布的 topic(全在 `/Catalyst/Demo/` 下)

| Topic | 类型 | 含义 |
|---|---|---|
| `Summary` | string | 一句话板子摘要(GFLOPS/DSP/AES/内存/加速比) |
| `Bench/<name>` | double | 每个 benchmark 结果,如 `neon_fma_gflops`、`dsp_biquad`、`aes_hw`、`aes_sw`、`mem_bw`、`fusion_latency`、`multicore_speedup` |
| `Pose` | struct:Pose2d | 融合位姿(x/y 米, θ 弧度) |
| `Velocity` | double[3] | vx, vy, ω |
| `Health` | double[3] | 位置 σ、航向 σ、ok(0/1) |
| `IMU/AccelX..Z`、`IMU/GyroX..Z` | double | LSM6DS3 原始值(m/s²、rad/s) |

benchmark 要占满一个核几秒, 所以在机器人上它只在启动约 30 秒后跑一次, 之后每 10 分钟一次,
在自己的线程里跑 (IMU 照常 10 Hz 推送), 跑在核心计划的后台核 0,2 上 (nice 10), 不碰 ghostd 的实时核 1。
ghostd 在跑的时候 (`/run/catalyst-ghostd.pid` 指向活进程) 跳过 3 核加速比测试, Summary 里会写明。
注意: 后台核只有 0 和 2, 所以 ghostd 不跑时测出的"3 核"加速比其实最多用到 2 个核。
传感器/位姿每 100ms 推一次; IMU 值按 IIO 的 `in_<类>_<轴>_scale` 或共享的 `in_<类>_scale` 换算成 m/s²、rad/s。

## 在 AdvantageScope 里看

1. 打开 AdvantageScope,File → Connect to NetworkTables
2. 填机器人/板的 IP,连上 NT 服务器
3. 加一个 `Pose2d` 视角,选 `Catalyst/Demo/Pose`,就能看到融合位姿轨迹在动

## 构建

`cargo build -p catalyst-demo --release`(云电脑)。镜像层面是
`os/package/catalyst-demo/` 包,defconfig 已启用。
