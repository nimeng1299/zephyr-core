# zephyr-core

## 安装原版 Minecraft Java 版

在项目根目录执行以下命令，从 Mojang 下载指定版本。首次安装需要下载客户端、依赖库和游戏资源。

```sh
cargo run --example install_vanilla -- 1.21.4 .minecraft/libraries .minecraft/versions/1.21.4/natives .minecraft/assets .minecraft/versions/1.21.4
```

版本号之后依次传入四个目录。缺失的目录会自动创建。

| 参数 | 写入内容 |
| --- | --- |
| `libraries` | 按当前平台规则选取的依赖和原生库 JAR，可跨版本共用 |
| `natives` | 解压后的本机动态库，建议每个版本单独指定 |
| `assets` | 资源索引、按哈希存储的资源、日志配置和旧版虚拟资源，可跨版本共用 |
| `game` | 直接写入 `<版本号>.json` 和 `<版本号>.jar`，需要时生成旧版 `resources` 目录 |

Rust 调用方可使用 [`minecraft::install::install_vanilla`](src/minecraft/install.rs)，
或参考[进度示例](examples/install_vanilla.rs)，向 `install_vanilla_with_progress` 额外传入实现了 `steppe::Progress` 的对象。
两个函数均会阻塞到安装成功或出错。失败后可用相同参数重试，安装器会重新获取版本清单，并复用大小和 SHA-1 校验通过的下载文件。
