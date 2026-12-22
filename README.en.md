# SpeedBackup

[繁體中文](README.md) · [简体中文](README.zh-CN.md) · [English](README.en.md)

A native Android app for backing up apps and data locally or remotely over SMB and WebDAV.

<p align="center">
 <a href="https://deepwiki.com/YAWAsau/SpeedBackup"><img src="https://deepwiki.com/badge.svg" alt="Ask DeepWiki" /></a>
 <a href="https://github.com/YAWAsau/SpeedBackup"><img src="https://img.shields.io/github/stars/YAWAsau/SpeedBackup?label=stars&style=flat-square" /></a>
 <a href="https://github.com/YAWAsau/SpeedBackup/releases"><img src="https://img.shields.io/github/downloads/YAWAsau/SpeedBackup/total?style=flat-square" /></a>
 <a href="https://github.com/YAWAsau/SpeedBackup/releases/latest"><img src="https://img.shields.io/github/v/release/YAWAsau/SpeedBackup?label=release&style=flat-square" /></a>
 <a href="https://choosealicense.com/licenses/gpl-3.0"><img src="https://img.shields.io/github/license/YAWAsau/SpeedBackup?label=License&style=flat-square" /></a>
 <a href="https://t.me/yawasau_script"><img src="https://img.shields.io/badge/Follow-Telegram-blue.svg?logo=telegram&style=flat-square" /></a>
</p>

<p align="center">
  <a href="https://github.com/YAWAsau/SpeedBackup/releases/latest">Download the latest release</a> ·
  <a href="docs/USER_GUIDE.md">User guide</a> ·
  <a href="docs/FAQ.md">FAQ</a> ·
  <a href="RELEASE_NOTES.md">Release notes</a> · <a href="CHANGELOG.md">Full changelog</a>
</p>

## Features

- **Standalone APK and automatic updates** — Launch SpeedBackup from your home screen. The APK includes the Rust backend and Android Dex. The app checks GitHub Releases for updates, verifies signatures and can install updates silently with root access.
- **Apps, system data and media** — Back up and restore APKs, split APKs, app data, OBB files, call history, SMS, Wi-Fi settings and custom folders in batches. Manage local and remote backups in the app.
- **App state and safeguards** — Back up and restore SSAIDs, permissions, AppOps and battery policies. The Rust daemon manages freezing for apps with exclusive UIDs. Installation checks use `SettingsProvider`.
- **Local and remote storage** — Discover devices on your LAN, stream backups and restores over SMB or WebDAV, and schedule backups with conditions.
- **Skip unchanged items** — SpeedBackup checks versions, sizes and recorded state to decide what needs another backup. It can clean up temporary archives in the background after an interruption.
- **Three languages and two interface styles** — Choose Traditional Chinese, Simplified Chinese or English. Both Material 3 and Miuix support light and dark themes and custom wallpapers.
- **Floating progress and task reconnection** — The floating window shows live progress and estimated time remaining. Reconnect to running jobs after leaving the app or reopening it after an update. SpeedBackup automatically archives diagnostic reports when errors occur.

Current version **v1683**. See the [release notes](RELEASE_NOTES.md) or [GitHub Releases](https://github.com/YAWAsau/SpeedBackup/releases/latest) for new features and fixes.

## Getting started

**Requirements include Android 9 or later, an ARM64 device and root access through Magisk, KernelSU, KernelSU Next or APatch.**

1. Download and install `SpeedBackup-v*.apk` from [Releases](https://github.com/YAWAsau/SpeedBackup/releases/latest).
2. Open SpeedBackup and follow the prompts to grant root access. The main screen opens automatically.
3. In **Settings → Backup settings**, choose a destination and the items to back up. Save your settings and open **Features** to start a backup or restore.

> **Migrating from the legacy script** — Install the standalone APK directly. Keep your original backups and confirm that the new version can read your existing directories before restoring. You can skip the old script’s online update.

GitHub’s **Source code** archives contain project files. Use the APK to install the app on your phone. For detailed instructions, see the [user guide](docs/USER_GUIDE.md).

## Remote sign-in and restore

- Restoring overwrites selected data. Keep a separate copy first. After restoring SSAIDs, reboot as soon as practical.
- Verify the device again after changing the remote account, password or address. See [remote sign-in rules](docs/USER_GUIDE.md#remote-auth).
- A signature mismatch blocks AppState restoration unless key rotation can be verified. See [restore safeguards](docs/ARCHITECTURE.md#restore-guards).

## Documentation

| Topic | Document |
|---|---|
| Backup, restore, remote connections, appearance and updates | [User guide](docs/USER_GUIDE.md) |
| Advanced settings | [Configuration reference](docs/CONFIGURATION.md) |
| Common questions, logs and verification coverage | [Troubleshooting](docs/FAQ.md) |
| Backend responsibilities, data formats and compatibility | [Architecture](docs/ARCHITECTURE.md) |
| Building from source | [Build guide](BUILDING.md) · [Upstream sources](docs/UPSTREAM_SOURCES.md) |

[Retained files and cleanup](docs/FAQ.md#retained-files) · [Limits without freezing](docs/ARCHITECTURE.md#unfrozen-consistency)

## Source code and builds

The repository bundles the upstream sources and dependencies required for the APK, Dex and Rust builds. Set up the tools in the [build guide](BUILDING.md), then run `./build.ps1` to build Dex, Rust and the APK in that order. Forks can generate their own signing identity without restoring a separate upstream bundle.

Required executables remain in `tools/`. The build sources for busybox, zstd and tar are maintained separately. See [upstream sources](docs/UPSTREAM_SOURCES.md).

The [complete Android Samba source kit](third_party/samba/README.md) includes upstream archives, build scripts and the [full patch](third_party/samba/speedbackup-samba.patch).

## Reporting issues

Include the version, steps to reproduce, screenshots and the `speed_debug` diagnostic archive exported by the app.

- [GitHub Issues](https://github.com/YAWAsau/SpeedBackup/issues)
- [Telegram channel](https://t.me/yawasau_script)
- QQ group `976613477`
- Coolapk [@落葉淒涼TEL](http://www.coolapk.com/u/2277637)

## Acknowledgments

Thank you to everyone who contributed code, ideas, testing and documentation.

<details>
<summary>Contributors and their work</summary>

Open **About → Acknowledgments** in the app to see avatars and contributions. Descriptions follow the interface language. Names keep their original spelling.

| Contributor | Contribution |
|--------|----------|
| [kmou424](https://github.com/kmou424)(臭批老k) | Verification design |
| skkk-10p | Early static native builds |
| 雨季少年 | Early Samba builds and server support, and the original idea for remote backups |
| h1jacker | WebDAV discovery and early builds |
| [雄氏老方](http://www.coolapk.com/u/665894)(屑老方) | Script update design |
| [sakuradairong](https://github.com/sakuradairong)(雨季騷年/胖子老陳) | WebDAV and SMB implementation and testing |
| [XayahSuSuSu](https://github.com/XayahSuSuSu) | Author of DataBackup, contributed SELinux context handling and early Dex support for the script |

`Documentation editors — Petit-Abba, YuKongA`

</details>

See [open-source licenses](docs/OPEN_SOURCE_LICENSES.md) for third-party components and licensing details.

## Support and licensing

If SpeedBackup helps you, please consider [supporting the project](https://paypal.me/YAWAsau?country.x=TW&locale.x=zh_TW).

SpeedBackup uses the [GNU GPL v3.0](LICENSE). Third-party components retain their own licenses.
