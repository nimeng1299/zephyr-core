# zephyr-core

## 检测本地 Minecraft Java 版

在项目根目录运行[命令行示例](examples/detect_version.rs)。不传参数时，程序按名称顺序检测 `target/versions/` 下的所有直接子目录，跳过普通文件，不递归扫描。

```sh
cargo run --example detect_version
```

传入路径时只检测指定的版本目录。Rust 调用方也可以向 [`minecraft::detect::detect_version`](src/minecraft/detect.rs) 传入单个版本目录。

```sh
cargo run --example detect_version -- target/versions/生存服
```

目录名必须与版本文件的主文件名完全相同，区分大小写。例如，`生存服/` 只匹配 `生存服.json` 和 `生存服.jar`，忽略 `1.21.4.json`。配置中的 `id` 可以是原始版本号。继承原版的配置可以没有本地 JAR。缺少可用配置或游戏版本号时，检测器会尝试从同名客户端 JAR 的 `version.json` 读取游戏版本。

检测成功返回 `Ok(Some(DetectedVersion))`，并将结果保存到版本目录下的 `.zephyr/version.json`。再次检测时，文件名、大小和修改时间均未变化就直接读取缓存。增删或修改同名文件、缓存损坏或格式过期时会重新检测。无法识别时返回 `Ok(None)`，不会新建缓存目录。读写失败会返回错误。

| 结果字段 | 含义 |
| --- | --- |
| `path` | 版本目录的绝对路径（Rust 类型为 `PathBuf`）。移动目录后再次检测会自动更新缓存中的路径 |
| `id` | 启动器配置 ID，仅有 JAR 时取客户端 ID |
| `minecraft_version` | 游戏版本，如 `1.20.1` 或 `25w01a` |
| `loader` | 原版 `vanilla`、`forge`、`neoforge`、`fabric`、`quilt`、`liteloader`、独立的 `optifine` 或 `unknown` |
| `loader_version` | 加载器版本，如 Forge 的 `47.2.0`，原版为 `null` |
| `version_type` | 配置中的版本类别，如 `release` 或 `snapshot` |

无法确认的版本号或版本类别在 Rust 中为 `None`，在 JSON 中为 `null`。检测全程离线，不检查依赖库和资源是否完整。

## 获取所有 Forge 版本

[查询示例](examples/list_forge_versions.rs) 从 [Forge 官方 Maven 清单](https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json) 获取全部构建，每行输出一个完整的 Maven 版本号。传入 Minecraft 版本号可精确筛选。

```sh
cargo run --example list_forge_versions
cargo run --example list_forge_versions -- 1.20.1
```

Rust 调用方可以通过 [`zephyr_core::minecraft::version::get_forge_versions()`](src/minecraft/version/forge.rs) 同步获取清单，遍历返回值的 `versions` 字段。若已有清单 JSON，可用 `ForgeVersions::from_json` 离线解析。

| 字段 | 含义 | 示例 |
| --- | --- | --- |
| `minecraft_version` | 对应的 Minecraft 版本 | `1.7.10` |
| `forge_version` | Forge 版本号 | `10.13.4.1614` |
| `branch` | 分支名，无分支时为 `None` | `Some("1.7.10")` |
| `maven_version` | 完整的 Maven 版本号，保留分支后缀 | `1.7.10-10.13.4.1614-1.7.10` |

## 安装原版 Minecraft Java 版

在项目根目录执行以下命令，安装 Mojang 最新稳定版。首次安装需要下载客户端、依赖库和游戏资源。

```sh
cargo run --example install_vanilla
```

终端会持续显示安装进度条、当前阶段和已用时间。进度条按已完成的阶段数推进，批量安装依赖库和资源时还会显示已处理的文件数。重定向输出时，进度按行记录。

可在版本号后指定安装名，省略时示例程序使用版本号作为安装名。下面的命令将 1.21.4 安装到 `target/versions/生存服/`，生成 `生存服.json` 和 `生存服.jar`。JSON 中的官方版本 ID 仍为 `1.21.4`。

```sh
cargo run --example install_vanilla -- 1.21.4 生存服
```

如需自定义安装位置，在安装名后依次传入四个目录。最后一个参数是版本根目录，安装器会在其中创建与安装名同名的子目录。

```sh
cargo run --example install_vanilla -- 1.21.4 生存服 .minecraft/libraries .minecraft/versions/生存服/natives .minecraft/assets .minecraft/versions
```

| 参数 | 默认目录 | 写入内容 |
| --- | --- | --- |
| `libraries` | `target/libraries` | 按当前平台规则选取的依赖和原生库 JAR，可跨版本共用 |
| `natives` | `target/versions/<安装名>/natives` | 解压后的本机动态库，建议每个安装单独指定 |
| `assets` | `target/assets` | 资源索引、按哈希存储的资源、日志配置和旧版虚拟资源，可跨版本共用 |
| `versions` | `target/versions` | 在 `<安装名>/` 下写入 `<安装名>.json` 和 `<安装名>.jar`，需要时生成旧版 `resources` 目录 |

Rust 调用方可使用 [`install_vanilla(id, name, libraries, natives, assets, versions)`](src/minecraft/install.rs)，
或参考[进度示例](examples/install_vanilla.rs)，向 `install_vanilla_with_progress` 额外传入实现了 `steppe::Progress` 的对象。
两个函数都会等待安装流程结束。依赖库（含原生库 JAR）或资源文件下载、校验失败时，安装器会跳过该文件及其解压或复制步骤，继续处理其余文件，最后写入版本 JSON 并返回 `Ok(InstalledVersion)`。

启动前请检查 `failed_downloads`。它按目标路径记录每个跳过的文件及失败原因，示例程序会在最后打印这些信息。缺少依赖库或资源可能影响游戏运行。用相同参数重试时，安装器会复用大小和 SHA-1 校验通过的文件。

版本清单、版本 JSON、客户端 JAR、日志配置和资源索引下载失败时，安装仍会返回 `Err`。

## 启动本地 Minecraft Java 版

[启动示例](examples/launch_minecraft.rs) 使用 `Account::test_user()` 返回的离线账户 Alex。第一个参数可以是 Java 可执行文件、JDK 目录或 `PATH` 中的 `java`，第二个参数是版本目录。

```sh
cargo run --example launch_minecraft -- java target/versions/生存服
```

示例默认从版本目录下的 `natives` 读取原生库，从 `versions` 的同级目录读取 `libraries` 和 `assets`。如果安装时自定义了目录，请依次传入这三个路径。

```sh
cargo run --example launch_minecraft -- "/path/to/jdk" .minecraft/versions/生存服 .minecraft/libraries .minecraft/versions/生存服/natives .minecraft/assets
```

启动器从版本目录读取同名 JSON，按当前系统选择依赖库和启动参数。配置包含 `inheritsFrom` 时，父版本应位于同级目录。只有 JAR 的版本可以被检测，但缺少启动所需的 JSON。请只运行来源可信的版本。启动器不会自动下载缺失文件。

Rust 调用方可以将 `detect_version` 返回的 `DetectedVersion` 传给 [`launch_minecraft(java, &version, &account, libraries, natives, assets)`](src/minecraft/launch.rs)。函数以版本目录为工作目录，在创建进程后立即返回 `MinecraftProcess`。可用 `child.wait()` 等待退出，用 `log_path` 查看本次日志。

每次运行的标准输出和标准错误都会写入 `<版本目录>/.zephyr/logs/<Unix 毫秒时间戳>.log`，例如 `1798523241138.log`。示例会打印进程 ID 和日志路径，并等待游戏退出。离线账户无法使用 Realms 等需要在线验证的服务。
