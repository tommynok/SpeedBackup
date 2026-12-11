package io.github.yawasau.speedbackup.webview

import java.io.File

    private fun quote(value: String) = "'" + value.replace("'", "'\\''") + "'"
    internal fun wrapGlobalMount(inner: String): String {
        val sh = "/system/bin/sh -c " + quote(inner)
        // Prefer --mount=/proc/1/ns/mnt over -t 1 -m: some Android 14 toybox/busybox
        // nsenter builds misparse `-t 1 -m --` and try to open /proc/0/ns/mnt.
        // Always include `--` and probe with `/system/bin/sh -c true` so toybox getopt
        // never tries to parse `-c` as an nsenter option.
        return "if [ /proc/self/ns/mnt -ef /proc/1/ns/mnt ]; then $sh" +
            "; elif command -v nsenter >/dev/null 2>&1 && nsenter --mount=/proc/1/ns/mnt -- /system/bin/sh -c true 2>/dev/null; then nsenter --mount=/proc/1/ns/mnt -- $sh" +
            "; elif command -v nsenter >/dev/null 2>&1 && nsenter -m/proc/1/ns/mnt -- /system/bin/sh -c true 2>/dev/null; then nsenter -m/proc/1/ns/mnt -- $sh" +
            "; elif command -v nsenter >/dev/null 2>&1 && nsenter -t 1 -m -- /system/bin/sh -c true 2>/dev/null; then nsenter -t 1 -m -- $sh" +
            "; else $sh; fi"
    }

// Emit this only inside extraction branches. The already-deployed path
// performs no shell probes and does not start a VM.
internal fun backendUnzip(directory: String, entry: String, deployed: Boolean = false): String {
    val target = "\"\$$directory\""
    val options = "-oq \"\$apk\" ${quote(entry)} -d $target"
    val required = if (entry == "assets/backend/*") {
        listOf("start.sh", "backup_settings.json").map { "assets/backend/$it" } +
            listOf("speednative", "classes.dex.payload", "tools.sh", "busybox", "cmd",
                "dex_check.sh", "find", "keycheck", "smbclient", "soc.json", "tar", "zstd")
                .map { "assets/backend/tools/$it" }
    } else listOf(entry)
    val paths = required.joinToString(" ") { quote(it) }
    val bootstrap = """CLASSPATH="${'$'}apk" /system/bin/app_process /system/bin io.github.yawasau.speedbackup.webview.BackendBootstrap "${'$'}extract_dir" >&2 &&
        chmod 700 "${'$'}extract_dir/busybox" && extract_backend "${'$'}extract_dir/busybox" unzip"""
    val installed = if (deployed) """ || extract_backend "${'$'}tools/busybox" unzip""" else ""
    // Older unzip implementations can return zero after skipping requested entries.
    // Check the staged files before letting the deployment touch the live runtime.
    return """
        (
            extract_dir=$target
            extract_backend() {
                "${'$'}@" $options || return 1
                for entry_path in $paths; do
                    extracted="${'$'}extract_dir/${'$'}entry_path"
                    [ -f "${'$'}extracted" ] && [ ! -L "${'$'}extracted" ] && [ -s "${'$'}extracted" ] || {
                        printf 'BACKEND_UNZIP_MISSING tool=%s entry=%s stage=%s\n' "${'$'}1" "${'$'}entry_path" "${'$'}extract_dir" >&2
                        return 1
                    }
                done
            }
            { command -v unzip >/dev/null 2>&1 && extract_backend unzip$installed || { $bootstrap; }; }
        ) >/dev/null || exit 1
    """.trimIndent()
}

// Both paths publish the same payload under deploy.lock and the console locks.
internal fun deploymentScript(filesDir: File, apk: String, release: String, hostUser: Int, background: Boolean): String {
    val base = File(filesDir, ".speedbackup")
    return """
                    set -eu
                    umask 077
                    export SPEEDBACKUP_HOST_USER=$hostUser
                    base=${quote(base.absolutePath)}
                    apk=${quote(apk)}
                    [ ! -L "${'$'}base" ] && mkdir -p "${'$'}base" && [ "${'$'}(stat -c %u "${'$'}base")" = 0 ] || exit 1
                    chmod 711 "${'$'}base"
                    cd "${'$'}base"
                    background=${if (background) 1 else 0}
                    if [ "${'$'}background" = 1 ]; then
                        [ -f schedule/current ] || exit 0
                        # Sleep in the kernel without holding deploy.lock while work is active.
                        for idle in console/active/lock ../.speedbackup_console/active/lock; do
                            [ -e "${'$'}idle" ] || continue
                            [ ! -L "${'$'}idle" ] && [ -f "${'$'}idle" ] || exit 1
                            (exec 9<"${'$'}idle"; flock -x 0 <&9)
                        done
                    fi
                    exec 8>>deploy.lock
                    lock_wait=0
                    until flock -xn 0 <&8; do
                        lock_wait=$((lock_wait + 1))
                        [ "${'$'}lock_wait" -lt 60 ] || { echo '部署仍由其他啟動程序處理，請稍後重試' >&2; exit 1; }
                        sleep 1
                    done
                    release=${quote("release-" + release)}
                    runtime="${'$'}base"
                    tools="${'$'}runtime/tools"
                    config=${quote(File(filesDir,"backup_settings.json").absolutePath)}
                    legacy_config=${quote(File(filesDir,"backup_settings.conf").absolutePath)}
                    service_lock="${'$'}runtime/console/active/lock"
                    upgrade_schedule() {
                        [ -f schedule/current ] || return 0
                        # Android mksh marks exec-opened descriptors close-on-exec.
                        # Pass the locked open description explicitly to the native helper.
                        if "${'$'}tools/speednative" speedscan schedule upgrade 9<&9 >schedule/upgrade.log 2>&1; then
                            rm -f schedule/upgrade.pending
                        else
                            echo '排程更新未完成，保留設定並於下次啟動重試' >&2
                            : >schedule/upgrade.pending
                        fi
                    }
                    if [ ! -f "${'$'}runtime/start.sh" ] || [ "${'$'}(cat "${'$'}tools/.deployed" 2>/dev/null)" != "${'$'}release" ]; then
                        (
                            [ -f "${'$'}apk" ] || exit 1
                            if [ "${'$'}background" = 1 ]; then
                                [ -f schedule/current ] || exit 0
                                pm path --user $hostUser io.github.yawasau.speedbackup.webview | grep -Fx "package:${'$'}apk" >/dev/null || exit 1
                            fi
                            lock_idle() {
                                if [ "${'$'}background" = 1 ]; then flock -x 0; return; fi
                                flock -xn 0 || { echo '目前工作使用其他後端版本' >&2; exit 1; }
                            }
                            if [ -f schedule/current ] && [ ! -e "${'$'}service_lock" ]; then
                                [ ! -L "${'$'}service_lock" ] || exit 1
                                mkdir -p console/active
                                : >>"${'$'}service_lock"
                            fi
                            if [ -e "${'$'}service_lock" ]; then
                                [ ! -L "${'$'}service_lock" ] && [ -f "${'$'}service_lock" ] || exit 1
                                exec 9<"${'$'}service_lock"
                                lock_idle <&9
                            fi
                            legacy_lock=../.speedbackup_console/active/lock
                            if [ -e "${'$'}legacy_lock" ]; then
                                [ ! -L "${'$'}legacy_lock" ] && [ -f "${'$'}legacy_lock" ] || exit 1
                                exec 7<"${'$'}legacy_lock"
                                lock_idle <&7
                            fi
                            stage="${'$'}(mktemp -d "${'$'}base/stage.XXXXXXXX")"
                            trap 'rm -rf "${'$'}stage"' EXIT
                            ${backendUnzip("stage", "assets/backend/*")}
                            payload="${'$'}stage/assets/backend"
                            mv "${'$'}payload/tools/classes.dex.payload" "${'$'}payload/tools/classes.dex"
                            chmod 700 "${'$'}payload/start.sh" "${'$'}payload"/tools/*
                            for dir in "${'$'}runtime" "${'$'}tools"; do
                                [ ! -L "${'$'}dir" ] && mkdir -p "${'$'}dir" && [ "${'$'}(stat -c %u "${'$'}dir")" = 0 ] || exit 1
                            done
                            chmod 711 "${'$'}runtime"
                            chmod 755 "${'$'}tools"
                            rm -f "${'$'}tools/.deployed" "${'$'}tools/.release"
                            for src in "${'$'}payload"/tools/*; do
                                mv -f "${'$'}src" "${'$'}tools/"
                            done
                            mv -f "${'$'}payload/start.sh" "${'$'}runtime/start.sh"
                            printf '%s\n' "${'$'}release" > "${'$'}stage/deployed"
                            mv -f "${'$'}stage/deployed" "${'$'}tools/.deployed"
                            upgrade_schedule
                        )
                    elif [ -f schedule/upgrade.pending ] && [ -f schedule/current ] && [ -f "${'$'}service_lock" ] && [ ! -L "${'$'}service_lock" ]; then
                        (exec 9<"${'$'}service_lock"; if flock -xn 0 <&9; then upgrade_schedule; fi)
                    fi
    """.trimIndent()
}

internal fun scheduleUpdateCommand(filesDir: File, apk: String, release: String, user: Int): String {
    val script = deploymentScript(filesDir, apk, release, user, true)
    return wrapGlobalMount("setsid /system/bin/sh -c " + quote(script) + " </dev/null >/dev/null 2>&1 &")
}
