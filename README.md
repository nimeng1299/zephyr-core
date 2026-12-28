# zephyr-core

## 安装原版 Minecraft Java 版

在项目根目录执行以下命令，安装 Mojang 最新稳定版。首次安装需要下载客户端、依赖库和游戏资源。

```sh
cargo run --example install_vanilla
```

终端会持续显示安装进度条、当前阶段和已用时间。进度条按已完成的阶段数推进，批量安装依赖库和资源时还会显示已处理的文件数。重定向输出时，进度按行记录。

只传版本号（如 `cargo run --example install_vanilla -- 1.21.4`）可指定版本，仍使用下表中的默认目录。
如需自定义安装位置，在版本号后依次传入四个目录。缺失的目录会自动创建。

```sh
cargo run --example install_vanilla -- 1.21.4 .minecraft/libraries .minecraft/versions/1.21.4/natives .minecraft/assets .minecraft/versions/1.21.4
```

| 参数 | 默认目录 | 写入内容 |
| --- | --- | --- |
| `libraries` | `target/libraries` | 按当前平台规则选取的依赖和原生库 JAR，可跨版本共用 |
| `natives` | `target/versions/<版本号>/natives` | 解压后的本机动态库，建议每个版本单独指定 |
| `assets` | `target/assets` | 资源索引、按哈希存储的资源、日志配置和旧版虚拟资源，可跨版本共用 |
| `game` | `target/versions/<版本号>` | 直接写入 `<版本号>.json` 和 `<版本号>.jar`，需要时生成旧版 `resources` 目录 |

Rust 调用方可使用 [`minecraft::install::install_vanilla`](src/minecraft/install.rs)，
或参考[进度示例](examples/install_vanilla.rs)，向 `install_vanilla_with_progress` 额外传入实现了 `steppe::Progress` 的对象。
两个函数均会阻塞到安装成功或出错。失败后可用相同参数重试，安装器会重新获取版本清单，并复用大小和 SHA-1 校验通过的下载文件。
