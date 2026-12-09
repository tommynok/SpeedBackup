"""Run production respawn guards with deterministic Android command fixtures."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SOURCE = (Path(__file__).resolve().parents[1] / "tools/tools.sh").read_text(encoding="utf8")


def function(name):
    a = SOURCE.index("\n" + name + "() {") + 1
    return SOURCE[a:SOURCE.index("\n}", a)+2] + "\n"


class RespawnTest(unittest.TestCase):
    def test_non_default_ime_uses_stable_gone_clear(self):
        shell = os.getenv("SB_TEST_SHELL") or shutil.which("bash")
        code = function("_restore_pkg_default_home_or_ime") + function("_restore_uses_frozen_uid_flow")
        code += r"""
set -e
sogou=com.sohu.inputmethod.sogou
gboard=com.google.android.inputmethod.latin
_speedbackup_cgroup_fast_settle_default_ime_pkg(){ [[ $1 = "${_DEFAULT_IME_PKG_CACHE:-}" ]]; }
_DEFAULT_IME_PKG_CACHE=$gboard
_restore_pkg_default_home_or_ime "$sogou"
if _restore_uses_frozen_uid_flow "$sogou"; then exit 1; fi
_restore_uses_frozen_uid_flow "$gboard"
_DEFAULT_IME_PKG_CACHE=$sogou
_restore_uses_frozen_uid_flow "$sogou"
if _restore_uses_frozen_uid_flow "$gboard"; then exit 1; fi
_DEFAULT_IME_PKG_CACHE=''
_restore_uses_frozen_uid_flow "$sogou"
_DEFAULT_IME_PKG_CACHE=__unset__
_restore_uses_frozen_uid_flow "$sogou"
_DEFAULT_IME_PKG_CACHE=$gboard
_restore_uses_frozen_uid_flow com.google.android.apps.nexuslauncher
if _restore_uses_frozen_uid_flow com.example.ordinary; then exit 1; fi
"""
        subprocess.run([shell], input=code.encode(), check=True)

    def test_receipts(self):
        shell = os.getenv("SB_TEST_SHELL") or shutil.which("bash")
        code = "".join(map(function, """
            _restore_block_state _restore_block_release _restore_blocks_release
            _restore_block_respawn _restore_internal_clear _restore_uses_frozen_uid_flow
            _restore_live_guard_final_kill_recheck_pkg
            _restore_live_guard_enabled _restore_fastpath_enabled _restore_pkg_default_home_or_ime
            _restore_live_guard_pkg_critical _cgroup_freezer_app_active_for_pkg
            _force_stop_pkg_verify_daemon _force_stop_pkg_best_effort _restore_status_flat_set
            _restore_status_kv_set _process_observer_direct_status_enabled _procwait_pkg_gone
        """.split()))
        code += r"""
fail(){ echo "FAIL $1"; exit 1; }
SPEEDBACKUP_RUN_TMPDIR=$PWD
TMPDIR=$PWD
user=0;USER_ID=0;name2=com.lemon.lvoverseas;name1=CapCut;FILE_NAME2=user
_speed_debug_log(){ :; }
_speedbackup_self_package(){ return 1; }
_speedbackup_tool_is_regular(){ :; }
_process_observer_status_cache_invalidate_pkg(){ :; }
_webdav_tmp_path(){ echo "$PWD/$1"; }
_root_daemon_call_args_hot(){ :; }
_dex_raw(){ :; }
_force_stop_pkg_daemon(){ return 0; }
_cgroup_freezer_start_app(){ CGROUP_FREEZER_APP_TOKEN=123;CGROUP_FREEZER_APP_PKG=$1; }
_cgroup_freezer_stop_app(){ CGROUP_FREEZER_APP_TOKEN=""; }
dex_hiddenapi_raw(){
    case $1 in
    forceStopPackageVerify) echo "FORCE_STOP_VERIFY ok=true package=$3 aliveAfter=$live" ;;
    restoreInternalClearQuiet)
        if [[ $6 = if-gone ]]; then _clear_receipt=$receipt; echo probe >> calls
        else [[ $(cat state) = 3 ]] || return 1;echo clear >>calls; fi ;;
    *) return 1 ;;
    esac
}
dumpsys(){
    echo state >> calls
    echo "Package [$name2] (123):"
    echo "codePath=/data/app/$version"
    echo "User 0: installed=true enabled=$(cat state)"
    echo "firstInstallTime=2026-12-06 18:28:21"
}
cmd(){
    case $2 in
    list) echo "package:$name2 uid:11199"; if [[ $shared = yes ]];then echo "package:shared uid:11199";fi ;;
    disable-user) echo 3 >state ;;
    default-state) [[ $release = fail ]] && return 1;echo 0 >state ;;
    enable) echo 1 >state ;;
    *) return 1 ;;
    esac
}
cat > wait.sh <<'EOF'
#!/bin/sh
if [ "$4" = 1500 ] && [ "$blocked" = yes ];then echo GONE;exit 0;fi
echo "TIMEOUT kind=pkg target=$3 count=2 pids=$pids"
exit 124
EOF
chmod +x wait.sh
EVENT_PROCWAIT_BIN=$PWD/wait.sh
version=original;live=false;export blocked=yes pids=123,124
receipt=INTERNAL_CLEAR_COMPLETE
_restore_internal_clear || fail normal
[[ $(cat calls) = probe ]] || fail overhead
receipt=INTERNAL_CLEAR_GUARD_REQUIRED
for init in 0 1; do
    echo $init >state
    ( _restore_internal_clear ) || fail escalation
    [[ $(cat state) = 3 ]] || fail disabled
    if [[ $init = 0 ]];then
        release=fail; _restore_blocks_release && fail retain;release=ok
    fi
    _restore_blocks_release || fail release
    [[ $(cat state) = "$init" ]] || fail original
done
echo 0 >state
for mode in live shared timeout empty; do
    live=false;shared=no;blocked=yes;pids=222
    case $mode in live) live=true ;; shared) shared=yes ;; timeout) blocked=no ;; empty) pids=none ;; esac
    : >calls
    ( _restore_internal_clear ) && fail "$mode"
    [[ $(cat state) = 0 ]] || fail rollback
    if grep -q clear calls; then fail unsafe;fi
done
pids=123;blocked=yes
( _restore_internal_clear ) || fail recovery
version=reinstalled
_restore_blocks_release || fail changed
[[ $(cat state) = 3 ]] || fail clobber

# The shell saw a quiet window, but the native admission check caught
# the providers returning before clear could mutate the destination.
name2=com.example.ordinary; name1=Ordinary
version=original; live=false; shared=no; blocked=yes; release=ok
echo 0 >state
_restore_live_guard_final_kill_recheck_pkg(){ :; }
: >calls
( _restore_internal_clear ) || fail late_respawn
[[ $(grep -Ec '^probe$' calls) = 2 && $(grep -Ec '^clear$' calls) = 1 ]] || fail late_respawn_order
[[ $(cat state) = 3 ]] || fail late_respawn_disabled
_restore_blocks_release || fail late_respawn_release
[[ $(cat state) = 0 ]] || fail late_respawn_original
"""
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run([shell], input=code.encode(), cwd=tmp, check=True)


if __name__ == "__main__":
    unittest.main()
