# SpeedBackup

[繁體中文](README.md) · [简体中文](README.zh-CN.md) · [English](README.en.md)

Android 应用与数据备份工具，提供原生 App 界面、本地备份及 SMB／WebDAV 远程备份。

<p align="center">
 <a href="https://deepwiki.com/YAWAsau/SpeedBackup"><img src="https://deepwiki.com/badge.svg" alt="Ask DeepWiki" /></a>
 <a href="https://github.com/YAWAsau/SpeedBackup"><img src="https://img.shields.io/github/stars/YAWAsau/SpeedBackup?label=stars&style=flat-square" /></a>
 <a href="https://github.com/YAWAsau/SpeedBackup/releases"><img src="https://img.shields.io/github/downloads/YAWAsau/SpeedBackup/total?style=flat-square" /></a>
 <a href="https://github.com/YAWAsau/SpeedBackup/releases/latest"><img src="https://img.shields.io/github/v/release/YAWAsau/SpeedBackup?label=release&style=flat-square" /></a>
 <a href="https://choosealicense.com/licenses/gpl-3.0"><img src="https://img.shields.io/github/license/YAWAsau/SpeedBackup?label=License&style=flat-square" /></a>
 <a href="https://t.me/yawasau_script"><img src="https://img.shields.io/badge/Follow-Telegram-blue.svg?logo=telegram&style=flat-square" /></a>
</p>

<p align="center">
  <a href="https://github.com/YAWAsau/SpeedBackup/releases/latest">下载最新版</a> ·
  <a href="docs/USER_GUIDE.md">使用指南</a> ·
  <a href="docs/FAQ.md">常见问题</a> ·
  <a href="RELEASE_NOTES.md">本次更新</a> · <a href="CHANGELOG.md">完整更新日志</a>
</p>

## 特色

- **独立 APK 运行与自动更新**：内嵌 Rust 后端与 Android Dex，从桌面图标启动。内置 GitHub Release 新版检测、签名验证与 Root 静默升级。
- **应用、系统与媒体备份**：批量备份／恢复 APK、Split APK、应用数据、OBB、通话记录、短信、Wi-Fi 设置与自定义文件夹，并支持完整本机与远程备份管理。
- **应用状态与安全守护**：支持 SSAID、权限、AppOps 与电池策略备份还原；采用 Rust 守护进程的独占 UID 冻结保护与 `SettingsProvider` 安装验证策略。
- **本机与远程**：支持 SMB／WebDAV、局域网设备探索、流式备份与恢复，以及附带运行条件的定时备份。
- **跳过未变更项目**：依版本、大小与状态记录判断是否需要重新备份；异常中断遗留的临时归档文件支持后台自动清理。
- **三种语言、两套界面**：可切换繁体中文、简体中文及英文，选用 Material 3 或 Miuix，支持深浅色与自定义壁纸。
- **悬浮窗与跨版本接回**：提供系统悬浮窗实时进度和预计剩余时间；切到后台或升级后重新打开应用，都能接续正在运行的任务，并自动封存异常诊断包。

目前版本：**v1683**。本次添加与修复见 [发行说明](RELEASE_NOTES.md) 或 [GitHub Releases](https://github.com/YAWAsau/SpeedBackup/releases/latest)。

## 开始使用

**需求：Android 9 以上、arm64 设备及 Root 权限（Magisk／KernelSU／KernelSU Next／APatch）。**

1. 从 [Releases](https://github.com/YAWAsau/SpeedBackup/releases/latest) 下载并安装 `SpeedBackup-v*.apk`。
2. 打开 SpeedBackup，依引导授予 Root 权限后即自动进入主界面。
3. 在「设置 → 备份设置」选择备份位置与项目，保存后到「功能」页开始备份或恢复。

> **旧版脚本用户迁移**：直接下载安装新版独立 APK 即可使用，先保留原备份，确认新版能读取既有目录后再开始还原，无须通过旧版脚本运行在线更新。

GitHub 自动产生的 **Source code** 压缩档为源代码，并非可安装的手机运行包。完整操作说明见 [使用指南](docs/USER_GUIDE.md)。

## 远程登录与还原

- 恢复会覆盖所选数据，请先另存副本。成功恢复 SSAID 后，建议尽快重启设备。
- 更改远程账号、密码或地址后，请重新验证设备。详见[远程登录规则](docs/USER_GUIDE.md#remote-auth)。
- 签名不匹配且无法验证密钥轮换关系时，会阻止恢复 AppState。详见[恢复保护机制](docs/ARCHITECTURE.md#restore-guards)。

## 文档

| 想了解的内容 | 文档 |
|---|---|
| 备份、恢复、远程连接、外观与更新 | [使用指南](docs/USER_GUIDE.md) |
| 高级设置字段 | [配置文件参考](docs/CONFIGURATION.md) |
| 常见问题、日志与核验范围 | [问题排查](docs/FAQ.md) |
| 后端分工、数据格式与兼容性 | [架构说明](docs/ARCHITECTURE.md) |
| 从源代码编译 | [构建指南](BUILDING.md) · [来源范围](docs/UPSTREAM_SOURCES.md) |

[保留文件与手动清理](docs/FAQ.md#retained-files) · [未冻结模式的限制](docs/ARCHITECTURE.md#unfrozen-consistency)

## 源代码与构建

本项目已附带 APK／Dex／Rust 所需的上游来源与依赖。依 [构建指南](BUILDING.md) 备妥工具后，直接运行 `./build.ps1`，即可依序构建 Dex、Rust 与 APK；Fork 可产生自己的签名，无须另外还原上游包。

项目保留 `tools/` 所需的可执行文件。busybox、zstd 和 tar 的构建源代码单独管理，详见[来源范围](docs/UPSTREAM_SOURCES.md)。

[Android Samba 完整源代码](third_party/samba/README.md)包含上游归档文件、重建脚本和[完整补丁](third_party/samba/speedbackup-samba.patch)。

## 问题反馈

请附上版本、重现步骤、截屏及 App 导出的 `speed_debug` 调试包。

- [GitHub Issues](https://github.com/YAWAsau/SpeedBackup/issues)
- [Telegram 频道](https://t.me/yawasau_script)
- QQ 群：`976613477`
- 酷安：[@落葉淒涼TEL](http://www.coolapk.com/u/2277637)

## 鸣谢

感谢所有提供代码、想法、测试与文档协助的贡献者。

<details>
<summary>查看贡献者与贡献内容</summary>

App 内可从「关于 → 鸣谢」查看头像与贡献说明；说明跟随界面语言，名称保留原样。

| 贡献者 | 贡献内容 |
|--------|----------|
| [kmou424](https://github.com/kmou424)(臭批老k) | 提供部分验证函数思路 |
| skkk-10p | 提供早期 native static 支持 |
| 雨季少年 | 提供早期 Samba 构建与服务器支持，远程备份思路发起者 |
| h1jacker | 提供自动发现 WebDAV 方案，以及早期各种构建支持 |
| [雄氏老方](http://www.coolapk.com/u/665894)(屑老方) | 提供自动更新脚本方案 |
| [sakuradairong](https://github.com/sakuradairong)(雨季騷年/胖子老陳) | 添加 WebDAV / SMB 功能与测试 |
| [XayahSuSuSu](https://github.com/XayahSuSuSu) | 数据备份 App 作者，提供 SELinux context 与脚本早期 Dex 支持 |

`文档编辑：Petit-Abba, YuKongA`

</details>

第三方组件及授权见 [开源授权说明](docs/OPEN_SOURCE_LICENSES.md)。

## 支持与授权

如果 SpeedBackup 对你有帮助，欢迎 [赞助支持](https://paypal.me/YAWAsau?country.x=TW&locale.x=zh_TW)。

本项目采用 [GNU GPL v3.0](LICENSE)，第三方组件依各自授权条款提供。
