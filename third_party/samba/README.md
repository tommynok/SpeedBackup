# SpeedBackup v1683 • Samba smbclient source kit

Samba 4.26.0pre1, upstream 90457660b180e435e95dd0a1f46c6aa63b50af50.
This source directory accompanies the Android ARM64 client distributed in SpeedBackup.
See COPYING.txt and individual upstream archives for license terms.

Windows PowerShell, MSYS2, Python 3, Perl, Git/GPG, JDK, Android SDK platform tools and NDK r30 (30.0.16248370) are required. Use a short ASCII path without spaces. Connect an authorized ARM64 Android test device for configure probes. Substitute its serial below. Check build.ps1 for tool paths and options.

    ./build.ps1 -BuildScope client -BuildProfile size -CacheRoot C:\sbbuild -DeviceSerial SERIAL

Find smbclient in dist/android-arm64-size. Keep the source archives and tools together. The build checks source pins, applies the Android and streaming patches, and installs the two verified authentication source files automatically. auth.patch shows the same two changes for review only. Do not apply it twice. Named SMB logins reject guest and anonymous sessions. Leave both fields empty to request anonymous access.

The release client was relinked with the patched sources using the original Android build cache. The patch replay and cached relink were checked against the APK. A clean-room rebuild may differ in build metadata.
Release smbclient SHA-256 3ca99f99aed4004260df7019d2edfba909c1c09349545bc50384d151430c5c93

## Patch inventory

Run the PowerShell build from this directory. The [source pins](tools/samba_android/source-pins.json) identify the upstream inputs. [SHA256SUMS](SHA256SUMS) covers the kit files. Use a fresh build cache for the first run.

| Scope | Files |
|---|---|
| Combined changes to the upstream Samba tree | [Full diff](speedbackup-samba.patch), [before and after hashes](tools/samba_android/patch-manifest.json) |
| Android portability and client output | [Android recipe](tools/samba_android/patch-samba.py), [patch coordinator](tools/samba_android/apply-patches.py) |
| Publisher and pipe uploads | [Publisher](tools/samba_android/patch-publisher.py), [pipe uploads](tools/samba_android/patch-pipe-upload.py) |
| Named SMB authentication | [Focused diff](auth.patch), [session handling](tools/samba_android/auth/source3/libsmb/cliconnect.c), [command line](tools/samba_android/auth/lib/cmdline/cmdline.c) |
| Build environment and dependencies | [Windows build](build.ps1), [Android build](tools/samba_android/build-samba.sh), [dependency build](tools/samba_android/build-crypto.sh), [libc compatibility](tools/samba_android/prepare_compat_libc.py), [static CRT](tools/samba_android/prepare-static-crt.py) |

The full diff is for inspection or manual application to the pristine Samba tree. It covers 36 changed files. The manifest also checks an unchanged header. The normal build runs the recipes automatically. Avoid applying either diff on top of a scripted build.
