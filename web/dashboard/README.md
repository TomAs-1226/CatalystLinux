# Catalyst Arc 监控仪表盘

网页已移到 `userland/crates/telemetryd/dashboard/index.html`, 编译进 telemetryd,
由它在 `http://<arc>:5805/` 提供, 不需要另外的 web 服务器, 也不需要外网。

直接用浏览器打开那个文件 (`file://`) 时, 加 `?ws=<arc-ip>:5805` 连接板子; 加
`?sim` 或点「模拟数据」看模拟数据。模拟数据有醒目的黄条标明, 页面不会自己切到
模拟数据。

后端与消息格式: `userland/crates/telemetryd/README.md`、`docs/telemetry/数据契约.md`。
