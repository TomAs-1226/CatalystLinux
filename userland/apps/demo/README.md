# catalyst-demo — 板子自我展示(性能 + 传感器,发布到 NetworkTables)

把这块 RK3506 板子的性能(benchmark)和传感器(融合位姿)实时发布到
NetworkTables,你在 AdvantageScope / Shuffleboard / FrcCatalyst 里直接看。

## 为什么是"NT 输出"而不是"GPU 渲染"

这块板(RK3506G2)**没有 GPU、没有显示器**(headless 传感器板,
`CONFIG_DRM is not set`)。所以"渲染"就是 NetworkTables 流本身 + 它喂给
AdvantageScope/仪表盘的画面;重活(向量运算)用 **NEON SIMD** 在三颗 A7 上跑。

## 怎么跑

```sh
# 默认连本机 NT 服务器 (127.0.0.1:5810)
catalyst-demo

# 或连机器人上的 NT 服务器
catalyst-demo 10.x.y.z:5810
```

需要一个 NT4 服务器在跑(WPILib ntcore、photonvision、或机器人代码里的
NetworkTables)。没服务器时程序会报错退出并提示。

## 发布的 topic(全在 `/Catalyst/Demo/` 下)

| Topic | 类型 | 含义 |
|---|---|---|
| `Summary` | string | 一句话板子摘要(GFLOPS/DSP/AES/内存/加速比) |
| `Bench/<name>` | double | 每个 benchmark 结果,如 `neon_fma_gflops`、`dsp_biquad`、`aes_hw`、`aes_sw`、`mem_bw`、`fusion_latency`、`multicore_speedup` |
| `Pose` | struct:Pose2d | 融合位姿(x/y 米, θ 弧度) |
| `Velocity` | double[3] | vx, vy, ω |
| `Health` | double[3] | 位置 σ、航向 σ、ok(0/1) |
| `IMU/AccelX..Z`、`IMU/GyroX..Z` | double | LSM6DS3 原始值(m/s²、rad/s) |

benchmark 每 10 秒重跑一轮(因为要占满核心几秒);传感器/位姿每 100ms 推一次。

## 在 AdvantageScope 里看

1. 打开 AdvantageScope,File → Connect to NetworkTables
2. 填机器人/板的 IP,连上 NT 服务器
3. 加一个 `Pose2d` 视角,选 `Catalyst/Demo/Pose`,就能看到融合位姿轨迹在动

## 构建

`cargo build -p catalyst-demo --release`(云电脑)。镜像层面是
`os/package/catalyst-demo/` 包,defconfig 已启用。
