'''Run production guard decisions with isolated Binder, journal and kernel fixtures.'''
import pathlib
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
JAVA = ROOT / 'dex/app/src/main/java/com/xayah/dex'
GUARD = ROOT / 'rust/src/guard'


def source(name):
    return (GUARD / (name + '.rs')).read_text(encoding='utf8')


def run_host(code):
    with tempfile.TemporaryDirectory() as tmp:
        exe = pathlib.Path(tmp) / 'guard.exe'
        subprocess.run(['rustc', '--edition=2021', '--test', '-A', 'dead_code', '-A', 'unused_imports',
                        '-', '-o', exe], input=code.encode(), check=True)
        subprocess.run([exe, '--test-threads=1'], check=True, cwd=tmp, timeout=20)


def section(text, start, end):
    begin = text.find(start)
    if begin < 0:
        raise AssertionError(f"Missing Rust fixture start {start!r}")
    finish = text.find(end, begin + len(start))
    if finish < 0:
        raise AssertionError(f"Missing Rust fixture end {end!r} after {start!r}")
    return text[begin:finish]


def common(events=False):
    src = source('coordinator')
    return ('' if events else 'mod events {#[derive(Default,Debug)]pub struct Observer;pub fn postflight_owns_lock(_: &super::Session){}}\n') + r'''
use std::{io::{self,Read,Write},fmt::Write as _,time::{Instant,Duration},fs,
    path::{Path,PathBuf},collections::{BTreeMap,BTreeSet},sync::{Mutex,MutexGuard,OnceLock}};
fn proc_birth(pid:i32)->i64{assert_eq!(pid,7);42}
''' + section(src, 'type Out', 'fn proc_birth(') + section(src, 'fn audio(', 'fn mark(') + r'''
static WARNINGS:Mutex<usize>=Mutex::new(0);
fn mark(_:i32,_:&str,reason:&str,warn:bool){
    if warn{assert_eq!(reason,"observer-refresh-pending");*WARNINGS.lock().unwrap()+=1;}
}
''' + section(src[src.index('fn mark('):], 'impl State', 'fn end_scope(')


def module(name):
    return f'#[path="{(GUARD / ("coord_" + name + ".rs")).as_posix()}"] mod {name};\n'


class GuardReleaseBehaviorTest(unittest.TestCase):
    def test_guard_postflight_always_releases(self):
        src = (JAVA / 'GuardEvents.java').read_text(encoding='utf8')
        methods = section(src, '    private static String restoreWake(', '    static String facts(')
        program = r'''
class Postflight {
    static int releases;
    static class AppWakeBlockUtil {
        static boolean hasPersistedPackage(int user,String pkg){return !pkg.equals("skip");}
        static String restorePersistedPackage(int user,String pkg,String reason){
            if(pkg.equals("exception"))throw new IllegalStateException("wake failed");
            return pkg;
        }
    }
    static String wakeLock(String key,boolean hold){
        if(!key.equals("71") || hold)throw new AssertionError();
        releases++;
        return "true";
    }
''' + methods + r'''
    public static void main(String[] args) throws Exception {
        for(String value:new String[]{"skip","failure","success","exception"}){
            int before=releases;
            try{
                String reply=stopPostflight(0,value,"restore_app_scope","71");
                if(value.equals("exception") || !reply.equals(value.equals("skip")?"SKIP":value))
                    throw new AssertionError();
            }catch(IllegalStateException e){
                if(!value.equals("exception") || !"wake failed".equals(e.getMessage()))throw e;
            }
            if(releases != before+1)throw new AssertionError();
        }
    }
}
'''
        with tempfile.TemporaryDirectory() as tmp:
            fixture = pathlib.Path(tmp) / 'Postflight.java'
            fixture.write_text(program, encoding='utf8')
            subprocess.run(['javac', fixture.name], cwd=tmp, check=True)
            subprocess.run(['java', 'Postflight'], cwd=tmp, check=True, timeout=10)

    def test_lost_postflight_keeps_independent_unlock_obligation(self):
        wake = section(source('coord_release'), 'fn wake(', 'pub(super) fn stop(')
        cleanup = section(source('coord_events'), 'pub(super) fn postflight_owns_lock', 'fn parse_rename(')
        run_host(r'''
use std::{io,fmt::Write,cell::{Cell,RefCell}};
fn invalid()->io::Error{io::ErrorKind::InvalidData.into()}
fn sanitize(s:&str)->&str{s}
fn is_ok(_: &str,_:&str)->bool{false}
mod service{pub fn streaming()->bool{true}}
#[derive(Default)]
struct Watch{wake:bool}
struct Events(RefCell<Watch>);
impl Events{
    fn close_reader(&self){}
    fn watch(&self)->std::cell::RefMut<'_,Watch>{self.0.borrow_mut()}
}
struct Session{events:Events,token:i32,user:i32,pkg:String,owner:String}
thread_local!{
    static CALLS:RefCell<Vec<String>>=RefCell::new(Vec::new());
    static LOST:Cell<bool>=Cell::new(false);
}
fn dex(op:&str,args:&[&str])->io::Result<String>{
    CALLS.with(|c|c.borrow_mut().push(op.to_owned()));
    match op{
        "stopPostflight" if LOST.with(|l|l.get())=>Err(io::ErrorKind::BrokenPipe.into()),
        "stopPostflight"=>Ok("SKIP".into()),
        "wakeLock"=>{assert_eq!(args,["42","false"]);Ok("true".into())},
        _=>panic!("unexpected call")
    }
}
mod events {use super::*;
''' + cleanup + '}\n' + wake + r'''
#[test]
fn independent_cleanup_only_on_loss(){
    for lost in [true,false]{
        LOST.with(|l|l.set(lost));
        let s=Session{events:Events(RefCell::new(Watch{wake:true})),token:42,user:0,
            pkg:"app.test".into(),owner:"restore_app_scope".into()};
        assert_eq!(wake(&s,&mut String::new()).is_err(),lost);
        events::stop_events(&s);
        let mut expected=vec!["stopPostflight"];
        if lost{expected.push("wakeLock");}
        CALLS.with(|c|assert_eq!(c.take(),expected));
    }
}
''')

    def test_preflight_lock_moves_or_unwinds(self):
        body = section(source('coordinator'), '#[derive(Default)]\nstruct PendingCpuLock', 'fn bind(')
        run_host(r'''
use std::sync::Mutex;
static RELEASED: Mutex<Vec<String>> = Mutex::new(Vec::new());
fn dex(op:&str,args:&[&str])->Result<(),()> {
    assert_eq!(op,"wakeLock");
    assert_eq!(args[1],"false");
    RELEASED.lock().unwrap().push(args[0].into());
    Ok(())
}
''' + body + r'''
#[test]
fn failed_start_releases_but_handoff_does_not() {
    drop(PendingCpuLock(Some(42)));
    let mut adopted = PendingCpuLock(Some(43));
    assert_eq!(adopted.0.take(),Some(43));
    drop(adopted);
    assert_eq!(*RELEASED.lock().unwrap(),vec!["42".to_string()]);
}
''')

    def test_release(self):
        # Exercise actual stop_snapshot, restore_package and action orchestration.
        # A failed END may have thawed the parent: never rescue or resend it.
        run_host(common() + module('actions') + module('release') + r'''
#[derive(Default)]
struct Fixture {
    steps:Vec<String>, samples:std::collections::VecDeque<char>,
    corrections:usize, read:usize, ends:usize, stop_ok:bool, muted:bool, mode:&'static str,
}
static FIX:Mutex<Option<Fixture>>=Mutex::new(None);
fn with<T>(f:impl FnOnce(&mut Fixture)->T)->T{
    f(FIX.lock().unwrap().as_mut().unwrap())
}
mod refresh{
    use super::*;
    pub(super) fn run(_: &mut State,_:i32,_:&str,reason:&str,_:i32,_:i32,_:bool,_:i64,_:Option<i32>)->Out {
        assert_eq!(reason,"local_read_complete");
        with(|f|f.steps.push("refresh".into()));
        Ok(String::new())
    }
}
mod service {pub fn streaming()->bool{false}}
fn stop_events(_: &Session){}
fn end_scope(s:&Session)->io::Result<()>{
    assert_eq!((s.user,s.pkg.as_str(),s.token),(0,"com.test.app",2));
    with(|f|{f.steps.push("end".into());f.ends+=1;require(f.stop_ok)})
}
fn frame(op:&str,entries:&[Entry],_:u64)->Out{
    assert_eq!(op,"THAW_SESSION 1500 FINAL");
    assert_eq!(entries.len(),1);
    let status=with(|f|if f.mode=="kept"{"kept"}else{"restored"});
    Ok(format!("CGFREEZER_SESSION_ENTRY index=0 pid=7 result={status}\nCGFREEZER_SESSION_DONE checked=1 failed=0\nCGFREEZER_SESSION_COMMIT token=2 retired=false"))
}
fn journal(op:&str,_:&[Entry])->Out{
    match op {
        "DEL 2"=>return Ok(String::new()),
        "PROC 7"=>return Ok("10001 42".into()),
        "CORRECT\n7\t10001\t42\tcom.test.app\tleaf/pid_7/cgroup.freeze\t\t"=>return Ok("true".into()),
        "CHECK_PIDS\n7 10001 42"=>return Ok("1".into()),
        _=>assert_eq!(op,"READ")
    }
    with(|f|f.read+=1);
    Ok(String::new())
}
fn dex(op:&str,args:&[&str])->Out{
    if op!="wake"{assert!(STATE.get().unwrap().try_lock().is_ok(),"held lock at {op}");}
    with(|f|f.steps.push(op.into()));
    match op {
        "wchan"=>Ok("7".into()),
        "verify"=>Ok("verified".into()),"wake"=>Ok("SKIP".into()),
        "audio"=>Ok(with(|f|f.muted.to_string())),
        "observerStop"=>{
            assert_eq!(args,["1","0","com.test.app"]);
            Ok("PROCESS_OBSERVER_DONE reason=test\n".to_owned()+&result("observer-stop",true,1,[-1;5],Some((true,true)),None))
        }
        "netStop"=>{
            assert_eq!(args,["3","0","com.test.app"]);
            Ok(result("uidnet-stop",true,3,[-1;5],Some((true,true)),None))
        }
        _=>panic!("unexpected action {op}"),
    }
}
fn native(cmd:&str,_:u64)->Out{
    with(|f|match cmd{
        "WCHAN_PID_LIST 0 7 frozen"=>Ok("CGFREEZER_WCHAN_ENTRY user=0 pid=7 uid=10001 expect=frozen match=false freezeKind=unknown\nCGFREEZER_WCHAN_DONE user=0 expect=frozen ok=false".into()),
        "WCHAN_PID_LIST 0 7 thawed"=>match f.samples.pop_front().expect("extra WCHAN probe"){
            'B'=>Ok("CGFREEZER_WCHAN_ENTRY user=0 expect=thawed pid=7 uid=10001 match=false freezeKind=v2\nCGFREEZER_WCHAN_DONE user=0 expect=thawed ok=false reason=expect_mismatch mismatch=1".into()),
            'G'=>Ok("CGFREEZER_WCHAN_ENTRY user=0 pid=7 uid=10001 expect=thawed match=true freezeKind=unknown\nCGFREEZER_WCHAN_DONE user=0 expect=thawed ok=true mismatch=0".into()),
            'U'=>Ok("CGFREEZER_WCHAN_ENTRY user=0 pid=7 uid=10001 expect=thawed match=true freezeKind=unknown\nCGFREEZER_WCHAN_DONE user=0 expect=thawed ok=true unknown=1".into()),
            'E'=>Err(invalid()),
            _=>panic!()
        }
        "THAW_BATCH com.test.app 0 700 7:10001:42:leaf/pid_7/cgroup.freeze"=>{
            f.corrections+=1;
            if f.mode=="lost"{return Err(invalid());}
            let pid=if f.mode=="wrong"{70}else{7};
            Ok(format!("CGFREEZER_THAW_BATCH_ENTRY index=0 pid={pid} ok=true\nCGFREEZER_THAW_BATCH_DONE ok=true checked=1 restored=1 failed=0"))
        }
        "THAW_PKG com.test.app 0 700"=>{f.corrections+=1;Ok("CGFREEZER_THAW_PKG_DONE ok=true package=com.test.app user=0".into())}
        "RESUME_PIDS com.test.app 0 7,8"=>{f.steps.push("resume".into());Ok("CGFREEZER_RESUME_DONE ok=true pidfdRequired=true".into())}
        _=>panic!("unexpected command {cmd}")
    })
}
#[test]
fn ordered_release_and_correction(){
    for (restore,stop_ok,samples,budget,expected,count) in [
        (true,false,"",2,false,0),
        (true,true,"BG",1,true,1),(true,true,"BB",1,false,1),
        (true,true,"BBB",2,false,2),(true,true,"BBG",2,true,2),
        (true,true,"B",0,false,0),(true,true,"U",1,true,0),(true,true,"E",1,false,0),
        (false,true,"B",2,true,0),(false,false,"",2,false,0)
    ] {
        *FIX.lock().unwrap()=Some(Fixture{samples:samples.chars().collect(),stop_ok,..Default::default()});
        let s=Session{user:0,pkg:"com.test.app".into(),token:2,submitted:true,active:true,
            owner:if restore{"restore_app_scope"}else{"backup_app_scope"}.into(),..Default::default()};
        *locked().unwrap()=State::default();
        locked().unwrap().sessions.insert(2,s);
        let args=format!("backupGuardRelease 0 com.test.app 1 2 3 1000 {budget} 7,8 1 700 1");
        let raw=actions::release(&args.split_whitespace().map(str::to_owned).collect::<Vec<_>>()).unwrap();
        assert_eq!(is_ok(&raw,"backup-guard-release"),expected,"{raw}");
        assert!(raw.contains(&format!("cgroupOk={expected}")),"{raw}");
        assert_eq!(locked().unwrap().sessions.contains_key(&2),!stop_ok);
        with(|f|{
            assert_eq!((f.corrections,f.read,f.ends),(count,count,1));
            assert!(f.samples.is_empty());
            assert!(f.steps.starts_with(&["refresh".into(),"wchan".into(),"observerStop".into(),"verify".into(),"end".into()]));
            assert!(f.steps.ends_with(&["netStop".into(),"resume".into()]));
        });
    }
    fs::create_dir_all("leaf/pid_7").unwrap();
    fs::write("leaf/pid_7/cgroup.freeze","1").unwrap();
    for (mode,samples,ok,corrections) in [
        ("kept","B",true,0),("untouched","B",true,0),("leaf","BG",true,1),
        ("leaf","BBB",false,2),("wrong","B",false,1),("lost","B",false,1)
    ]{
        *FIX.lock().unwrap()=Some(Fixture{samples:samples.chars().collect(),stop_ok:true,mode,..Default::default()});
        let e=Entry{pid:7,uid:10001,birth:42,path:"leaf/pid_7/cgroup.freeze".into(),
            original:if mode=="kept"{"1"}else{"0"}.into(),saw_thaw:mode!="untouched",..Default::default()};
        let s=Session{user:0,pkg:"com.test.app".into(),token:2,submitted:true,active:true,entries:vec![e],
            owner:if mode=="kept"{"restore_app_scope"}else{"backup_app_scope"}.into(),..Default::default()};
        *locked().unwrap()=State::default();
        locked().unwrap().sessions.insert(2,s);
        let raw=actions::release(&"backupGuardRelease 0 com.test.app 1 2 3 1000 2 -".split_whitespace().map(str::to_owned).collect::<Vec<_>>()).unwrap();
        assert_eq!(is_ok(&raw,"backup-guard-release"),ok,"{raw}");
        with(|f|{assert_eq!((f.corrections,f.read,f.ends),(corrections,0,1));assert!(f.samples.is_empty());});
    }
    with(|f|f.muted=true);
    assert!(!actions::kill_ok(&actions::kill(&mut State::default(),0,"com.test.app",7,700,"test").unwrap()));
    assert!(actions::resume(0,"com.test.app","7,0").is_err());
}
''')

    def test_idle_native_scope_still_requires_end(self):
        scope = source('scope_client')
        run_host(common() + r'''
fn dex(_:&str,_:&[&str])->Out{unreachable!()}
#[test]
fn scope_matrix(){
    for i in 0..16 {
        let mut s=Session{owner:"restore_app_scope".into(),submitted:i&8!=0,native_uid:i&1!=0,guard:i&2!=0,..Default::default()};
        if i&4!=0{s.entries.push(Entry::default());}
        assert_eq!(s.needs_end(),i&9!=0||i&6==6);
    }
}
mod wire{
    use super::*;
    use std::io::ErrorKind;
    static CALLS:Mutex<Vec<Vec<u8>>>=Mutex::new(Vec::new());
    fn request(reply:&str,frame:&[u8],_:&mut Option<Peer>,_:Instant)->io::Result<Vec<u8>>{
        CALLS.lock().unwrap().push(frame.to_vec());
        Ok(reply.as_bytes().to_vec())
    }
''' + section(scope, 'const BACKOFF:', 'pub(crate) fn socket(') + section(scope, 'fn remaining(', 'fn identity(') + section(scope, 'fn admit(', 'pub(crate) fn leases(') + r'''
    #[test]
    fn exact_scope_exchange(){
        let mut waits=vec![];let mut calls=0;
        assert_eq!(admit(true,||{calls+=1;Ok(if calls<=6 {b"CGFREEZER_SCOPE result=BUSY\n".to_vec()}else{b"CGFREEZER_SCOPE result=PARENT\n".to_vec()})},|v|{waits.push(v);Ok(())}).unwrap(),"PARENT");
        assert_eq!(waits,[2,4,8,16,32,64]);
        for raw in ["","ERROR\n","CGFREEZER_SCOPE result=BUSY","CGFREEZER_SCOPE result=RELEASED",
                    "CGFREEZER_SCOPE result=LEAF\n","CGFREEZER_SCOPE result=RELEASED\r\n",&"x".repeat(128)]{
            CALLS.lock().unwrap().clear();
            assert!(end(raw,0,"com.test.app",2).is_err());
            assert_eq!(CALLS.lock().unwrap().as_slice(),[b"SCOPE_END 0 com.test.app -1 2\n".to_vec()]);
        }
        CALLS.lock().unwrap().clear();
        assert!(end("",0,"com.test.app",-1).is_err());
        assert!(begin("ERROR\n",0,"com.test.app",10000,2,"exclusive-respawn").is_err());
        end("CGFREEZER_SCOPE result=RELEASED\n",0,"com.test.app",2).unwrap();
        assert_eq!(CALLS.lock().unwrap().as_slice(),[
            b"SCOPE_BEGIN 0 com.test.app 10000 2 exclusive-respawn\n".to_vec(),b"SCOPE_END 0 com.test.app -1 2\n".to_vec()]);
    }
}
''')

    def test_new_v1_receipt_uses_exact_managed_group(self):
        run_host(common() + r'''
fn dex(_:&str,_:&[&str])->Out{unreachable!()}
#[test]
fn managed_group(){
    let row="CGFREEZER_FREEZE_DONE ok=true backend=v1 pid=7 path=/sys/fs/cgroup/freezer/cgroup.procs groupState=/sys/fs/cgroup/freezer/speedbackup_frozen_7/freezer.state";
    assert_eq!(managed_path(row,7),"/sys/fs/cgroup/freezer/speedbackup_frozen_7/cgroup.procs");
    for bad in [row.replace("pid=7","pid=70"), row.replace("ok=true","ok=false"),
                row.replace("backend=v1","backend=v2"),row.replace("frozen_7","frozen_8")]{
        assert!(managed_path(&bad,7).is_empty());
    }
}
''')

    def test_main_frame_reuse_matches_daemon_protocol(self):
        refresh = source("coord_refresh")
        run_host(common() + r'''
fn dex(_:&str,_:&[&str])->Out{unreachable!()}
fn native(command:&str,_:u64)->Out{Ok(command.to_string())}
''' + section(refresh, 'const NOT_READY', 'fn key(') + r'''
#[test]
fn exact_main_frame(){
    for n in [i32::MAX,7,0,i32::MIN] {
        let pkg=if n==i32::MAX{"a.".to_string()+&"b".repeat(126)}else{"a.b".into()};
        let birth=if n==7{1}else{i64::MAX};
        for v1 in [true,false]{
            let s=Session{pkg:pkg.clone(),user:n,token:n,v1,..Default::default()};
            let raw=request(&s,1000,n,true,birth,true,false);
            if n<=1{assert!(raw.is_err());continue;}
            let suffix=if v1{"observer-main-v1"}else{"observer-main-v2"};
            assert_eq!(raw.unwrap().unwrap(),format!("FREEZE_PKG_REFRESH {pkg} {n} 1000 {n} {birth} {n} {suffix}"));
        }
    }
}
''')

    def test_fragmented_and_oversized_leaf_receipts(self):
        # Production reply buffer and one-shot sender, with only the
        # Linux cancellation descriptor replaced by a host stub.
        core = source('local_core')
        reply = section(core, 'pub(super) enum Reply', 'pub(crate) fn call(')
        reply = reply.replace('pub(super) ', '')
        run_host(r'''
use std::{io::{self,Write},sync::mpsc,thread,net::Shutdown};
struct PipeReader;
struct UnixStream;
impl PipeReader{fn as_raw_fd(&self)->i32{1}}
impl UnixStream{
    fn as_raw_fd(&self)->i32{2}
    fn shutdown(&self,_:Shutdown)->io::Result<()>{unreachable!()}
    fn flush(&mut self)->io::Result<()>{unreachable!()}
    fn write(&mut self,_:&[u8])->io::Result<usize>{unreachable!()}
}
fn error()->io::Error{io::ErrorKind::BrokenPipe.into()}
''' + reply + r'''
#[test]
fn read_bounded_fragments(){
    for size in [0,1,4095,4096,4097,262144,262145] {
        let (tx,rx)=mpsc::channel();
        let mut peer=Reply::Local{cancel:PipeReader,result:Some(tx),bytes:Vec::new()};
        let data=vec![42;size];
        let write=data.chunks(31).try_for_each(|b|peer.write_all(b));
        drop(peer);
        if size>262144 {assert!(write.is_err() && rx.recv().is_err())}
        else {assert_eq!(rx.recv().unwrap(),data);}
    }
    let (tx,rx)=mpsc::channel();
    let mut peer=Reply::Local{cancel:PipeReader,result:Some(tx),bytes:Vec::new()};
    drop(rx);
    assert!(peer.finish().is_err());
    assert!(peer.write_all(b"retry").is_err());
}
''')

    def test_departed_and_renamed_observer_events(self):
        src = source('coord_events')
        # Compile the actual reader loop and event logic. Replace child pipes
        # and /proc readers, retaining all admission and ownership checks.
        session = source('freezer_sessions')
        departed = section(session,'if op == "DEPARTED"','if op == "PACKAGE"')
        stat = (ROOT / 'rust/src/runtime/proc_stat.rs').as_posix()
        event = (section(src, 'use super::*;', 'pub(super) fn start_events(')
                 + section(src,'fn parse_rename(', 'fn watch_rename(')
                 + '''fn fixture_reader(owner:&Arc<Observer>, token:i32, user:i32, pkg:&str,
                                uid:i32, stdout:&[u8])->io::Result<()> {\n'''
                 + section(src, 'let mut reader = BufReader::new(stdout);', 'fn cmdline(')
                 + '''fn cmdline(_:i32)->String{ F.with_borrow(|f|f.name.to_owned()) }
fn uid_of(_:i32)->i32 { F.with_borrow(|f|f.uid) }
'''
                 + src[src.index("fn primary<'a>"):])
        # Replace only the pipe write, preserving production validation and encoding.
        pipe = """        self.child
            .as_mut()
            .and_then(|c| c.stdin.as_mut())
            .is_some_and(|stdin| stdin.write(&frame).is_ok_and(|n| n == 12))"""
        self.assertEqual(event.count(pipe), 1, "expected one Watch::write_hint pipe write")
        event = event.replace(pipe, "        F.with_borrow_mut(|f|f.hints.push(frame)); true")
        run_host(common(True) + f'#[path="{stat}"] mod proc_stat;\n' + r'''
#[derive(Default)]
struct Fixture {
    hints:Vec<[u8;12]>, sent:Vec<String>, receipt:&'static str, frozen:bool,
    name:&'static str, uid:i32, prepared:usize, refreshes:Vec<(i32,i64)>, stat:Option<String>
}
thread_local!{static F:std::cell::RefCell<Fixture>=Default::default();}
fn proc_state_char_rs(_:i32)->char{
    F.with_borrow(|f|f.stat.as_ref().and_then(|s|proc_stat::field(s,0)).and_then(|s|s.chars().next()).unwrap_or('-'))
}
mod journal_fixture {
    use super::*;
    pub(super) fn check(op:&str,pid:i32)->Out{
        let gone=||->io::Result<bool>{Ok(F.with_borrow(|f|f.stat.is_none()))};
''' + departed + r'''
        panic!("unexpected journal command {op}")
    }
}
fn journal(op:&str,_:&[Entry])->Out{
    assert_eq!(op,"DEPARTED 7");journal_fixture::check("DEPARTED",7)
}
fn dex(op:&str,_:&[&str])->Out{
    match op{
        "audio"=>Ok("false".into()),
        "prepareLeaf"=>{
            assert!(STATE.get().unwrap().try_lock().is_ok());
            F.with_borrow_mut(|f|{assert_eq!(f.hints.len(),2);f.prepared+=1});
            Ok("".into())
        }
        _=>panic!("unexpected binder request {op}")
    }
}
fn native(command:&str,_:u64)->Out{
    if command=="SCOPE_PID_COVERED 0 com.fixture 1337 7 42"{
        return Ok(format!("CGFREEZER_SCOPE result={}",F.with_borrow(|f|if f.frozen{"COVERED"}else{"RESCAN"})));
    }
    assert!(command.starts_with("SCOPE_OBSERVER_EVENT 0 com.fixture 10001 1337 7 "));
    if command.ends_with(" bound"){assert!(STATE.get().unwrap().try_lock().is_ok(),"bound event held global lock");}
    F.with_borrow_mut(|f|{
        f.sent.push(command.split_whitespace().last().unwrap().into());
        Ok(format!("CGFREEZER_SCOPE result={}",f.receipt))
    })
}
mod refresh{
    use super::*;
    pub(super) fn run(_: &mut State,u:i32,p:&str,reason:&str,_:i32,pid:i32,exact:bool,birth:i64,t:Option<i32>)->Out{
        assert!(STATE.get().unwrap().try_lock().is_err(),"refresh without state ownership");
        assert_eq!((u,p,pid),(0,"com.fixture",7));
        assert_eq!(exact,birth>0);
        if reason=="native-leaf-main-event"{assert_eq!(t,Some(1337));}
        if exact&&birth!=42{return Err(invalid());}
        F.with_borrow_mut(|f|f.refreshes.push((pid,birth)));
        Ok(result("cgroup-refresh",true,-1,[-1;5],None,None))
    }
}
mod events{
''' + event + r'''
    fn reset(){
        *locked().unwrap()=State::default();
        let s=Session{user:0,pkg:"com.fixture".into(),owner:"backup_app_scope".into(),token:1337,
            active:true,native_uid:true,observed_uid:10001,..Default::default()};
        s.events.watch().ready=true;
        locked().unwrap().sessions.insert(1337,s);
        F.replace(Fixture{receipt:"COVERED",frozen:true,name:"com.fixture",uid:10001,..Default::default()});
    }
    fn session(edit:impl FnOnce(&mut Session)){
        edit(locked().unwrap().sessions.get_mut(&1337).unwrap());
    }
    fn event(op:&str,rest:&str)->String{
        let args=format!("0 com.fixture {rest}");
        run(op,&args.split_whitespace().map(str::to_string).collect::<Vec<_>>()).unwrap()
    }
    #[test]
    fn departed_requires_birth_loss_and_ack(){
        reset();
        for (state,reply,dispatch,ok) in [
            ("","COVERED",1,true),("Z","COVERED",1,true),("X","COVERED",1,true),("x","COVERED",1,true),
            ("Z","INVALIDATED",1,true),("Z","RESCAN",1,false),("Z","HARD",1,false),
            ("S","COVERED",0,false),("R","COVERED",0,false),("D","COVERED",0,false),
            ("T","COVERED",0,false),("?","COVERED",0,false)]{
            F.with_borrow_mut(|f|{f.sent.clear();f.receipt=reply;f.stat=match state{
                ""=>None,"?"=>Some("malformed".into()),v=>Some(format!("7 (name) extra) {v} 1 2 3"))
            }});
            assert_eq!(event("observeDepartedBackupPid","10001 7"),ok.to_string());
            F.with_borrow(|f|{assert_eq!(f.sent.len(),dispatch);assert!(f.sent.iter().all(|v|v=="death"));});
        }
        F.with_borrow_mut(|f|f.stat=None);
        session(|s|s.native_uid=false);
        assert_eq!(event("observeDepartedBackupPid","10001 7"),"false");
        session(|s|s.native_uid=true);
        for reply in ["RESCAN","COVERED"]{
            F.with_borrow_mut(|f|f.receipt=reply);
            assert_eq!(event("reconcileBackupObserverRefresh","10001 7"),reply);
            assert_eq!(*WARNINGS.lock().unwrap(),1);
        }
        session(|s|s.owner="restore_app_scope".into());
        assert_eq!(event("observeDepartedBackupPid","10001 7"),"false");
        assert_eq!(event("reconcileBackupObserverRefresh","10001 7"),"HARD");
        F.with_borrow(|f|assert_eq!(f.sent,["refresh","refresh"]));
    }
    #[test]
    fn interleaved_births(){
        let o=Observer::default();
        o.publish(7,41); o.publish(8,50);
        assert!(o.watch().completed(7,41));assert!(!o.watch().completed(7,42));assert!(!o.watch().completed(0,0));
        for _ in 0..100{o.publish(8,50);}
        assert!(o.watch().completed(7,41));
        for i in 100..132{o.publish(i,i as i64);}
        assert!(!o.watch().completed(7,41));assert!(o.watch().completed(131,131));
    }
    #[test]
    fn exact_callbacks_and_rename(){
        reset();
        let fast=||event("observeBackupProcessFast","10001 7 bound");
        assert_eq!(fast(),"COVERED");
        F.with_borrow_mut(|f|f.receipt="TARGET");
        assert_eq!(fast(),"COVERED");
        F.with_borrow_mut(|f|f.frozen=false);
        assert_eq!(fast(),"RESCAN");
        session(|s|s.owner="restore_app_scope".into());
        assert_eq!(fast(),"null");
        session(|s|{s.respawn=true;assert!(s.leaf_events());s.respawn=false;s.owner="backup_app_scope".into();s.native_uid=false;});
        assert_eq!(fast(),"null");
        session(|s|s.native_uid=true);
        assert_eq!(event("observeBackupProcessFast","10001 -1 bound"),"null");
        locked().unwrap().poisoned=true;
        assert_eq!(fast(),"null");
        locked().unwrap().poisoned=false;
        session(|s|s.v1=true);
        F.with_borrow_mut(|f|f.frozen=true);
        assert_eq!(fast(),"COVERED");
        F.with_borrow_mut(|f|{assert_eq!(f.sent,["bound","bound","bound"]);assert_eq!(f.refreshes,[(7,-1),(7,-1),(7,42)]);f.name="<pre-initialized>";});
        for args in ["10001 7","110001 7","10001 0"]{event("hintMainBirth",args);}
        assert_eq!(event("observeLeafProcessHint","7 true"),"false");
        F.with_borrow(|f|{
            assert_eq!(f.prepared,1);
            assert_eq!(&f.hints[0][4..],&(-10001i64).to_be_bytes());
            assert_eq!(&f.hints[1][4..],&0i64.to_be_bytes());
        });
        for v2 in [false,true]{
            session(|s|{s.v1=!v2;s.v2=v2;});
            for frozen in [false,true]{
                F.with_borrow_mut(|f|f.frozen=frozen);
                let count=F.with_borrow(|f|f.hints.len());
                assert_eq!(event("reconcileBoundRename","10001 7"),frozen.to_string());
                F.with_borrow(|f|{assert_eq!(f.hints.len(),count+1);assert_eq!(&f.hints[count][4..],&42i64.to_be_bytes());});
            }
        }
        let count=F.with_borrow(|f|f.hints.len());
        F.with_borrow_mut(|f|f.uid=0);
        assert_eq!(event("reconcileBoundRename","10001 7 true"),"false");
        F.with_borrow_mut(|f|f.uid=10002);
        assert_eq!(event("reconcileBoundRename","10001 7 true"),"false");
        F.with_borrow_mut(|f|{assert_eq!(f.hints.len(),count+2);f.uid=10001;f.receipt="INVALIDATED";});
        assert_eq!(fast(),"INVALIDATED");
        let owner=locked().unwrap().sessions[&1337].events.clone();
        let reader=|line:&str|fixture_reader(&owner,1337,0,"com.fixture",10001,line.as_bytes()).unwrap();
        reader("CGFREEZER_RENAME_PID 7 10001 41\n");
        assert!(!owner.watch().completed(7,41));
        reader("CGFREEZER_RENAME_PID 7 10001 42\n");
        assert!(owner.watch().completed(7,42));
        for bad in ["","0","-1","+2","3 ","9223372036854775808"]{
            assert!(parse_rename(&format!("CGFREEZER_RENAME_PID 7 10001 {bad}"),0).is_none());
        }
        assert!(parse_rename("CGFREEZER_RENAME_PID 7 10001 9223372036854775807",0).is_some());
    }
}
''')

    def test_provider_event_wait(self):
        observer = (JAVA / 'ProcessObserverUtil.java').read_text(encoding='utf-8')
        start = observer.index('        private final Object providerSignal')
        end = observer.index('        synchronized void reconcileAfterGap', start)
        wait = observer[start:end].replace('android.os.SystemClock.elapsedRealtime()',
                                          '(System.nanoTime() / 1000000L)')
        harness = r'''
import java.util.concurrent.atomic.*;
class ProviderEvents {
    AtomicBoolean running = new AtomicBoolean(true), gapPending = new AtomicBoolean(false);
    AtomicInteger actions = new AtomicInteger(1), matches = new AtomicInteger(), nativeLogdMatches = new AtomicInteger();
    boolean nativeLogdEnabled, subscriptionChecked;
    NativeLogdObserver nativeLogdObserver;
    static class NativeLogdObserver {
        AtomicBoolean active = new AtomicBoolean(true), eventGap = new AtomicBoolean();
        AtomicInteger reconnects = new AtomicInteger();
    }
''' + wait + r'''
    public static void main(String[] args) throws Exception {
        ProviderEvents p = new ProviderEvents();
        p.subscriptionChecked = true;
        if (!p.awaitProvider(false,0,0,1)) throw new AssertionError();
        long start = System.nanoTime();
        if (!p.awaitProvider(true,0,0,1) || System.nanoTime()-start < 349000000L)
            throw new AssertionError("quiet window shortened");
        Thread event = new Thread(() -> {
            synchronized(p.providerSignal) {
                p.matches.incrementAndGet();
                p.signalProvider();
            }
        });
        synchronized(p.providerSignal) {
            event.start();
            if (p.awaitProvider(true,0,0,1)) throw new AssertionError("missed process");
        }
        event.join();
        p.nativeLogdEnabled = true;
        if (p.awaitProvider(true,1,0,1)) throw new AssertionError("missing reader");
        p.nativeLogdObserver = new NativeLogdObserver();
        p.nativeLogdObserver.eventGap.set(true);
        if (p.awaitProvider(true,1,0,1)) throw new AssertionError("gap");
    }
}
'''
        with tempfile.TemporaryDirectory() as tmp:
            source = pathlib.Path(tmp) / 'ProviderEvents.java'
            source.write_text(harness, encoding='utf-8')
            subprocess.run(['javac', source.name], cwd=tmp, check=True)
            subprocess.run(['java', 'ProviderEvents'], cwd=tmp, check=True, timeout=10)

    def test_uid_only_death_keeps_backup_observer_fast_path(self):
        observer = (JAVA / 'ProcessObserverUtil.java').read_text(encoding='utf-8')
        start = observer.index('        void onProcessEvent(')
        end = observer.index('        private String observeBackupProcessFast(', start)
        callback = observer[start:end].replace('android.os.SystemClock.elapsedRealtime()', '1L')
        harness = r'''
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

class ObserverIdentityBehavior {
    void signalProvider() {}
    final AtomicBoolean running = new AtomicBoolean(true);
    final AtomicInteger events = new AtomicInteger();
    final AtomicInteger matches = new AtomicInteger();
    final int targetUid = 10001, userId = 0;
    final String packageName = "com.fixture";
    long firstProcessMatchMs;
    boolean callbacksReady = true, fastPathPoisoned;
    int nativeCalls, fallbackCalls, gapCount;

    int userIdFromUid(int uid) { return uid / 100000; }
    String readCmdline(int pid) { return pid > 0 ? packageName : ""; }
    boolean isProcessDiedCallback(String callback) { return "onProcessDied".equals(callback); }
    String sanitize(String text) { return text; }
    void logLine(String line) {}
    void markGapDuringBootstrap() { gapCount++; }
    boolean nativeCoveredEvent(String outcome) { return "COVERED".equals(outcome); }

    String observeBackupProcessFast(int pid, int uid, String event) {
        if (!callbacksReady || pid <= 0 || fastPathPoisoned) return null;
        nativeCalls++;
        return "COVERED";
    }

    void performAction(String callback, int pid, int uid, String processName, String priorObservation) {
        fallbackCalls++;
        if (isProcessDiedCallback(callback) && pid <= 0) fastPathPoisoned = true;
    }

    public static void main(String[] args) {
        ObserverIdentityBehavior observer = new ObserverIdentityBehavior();
        observer.onProcessEvent("onProcessDied", 0, 10001, "dead", "true", 4);
        observer.onProcessEvent("onProcessDied", -1, 10001, "dead", "true", 4);
        observer.onProcessEvent("onProcessDied", 7, 10001, "dead", "true", 4);
        observer.onProcessEvent("onForegroundActivitiesChanged", 8, 10001, "foreground", "true", 1);
        if (observer.nativeCalls != 2 || observer.fallbackCalls != 0 || observer.fastPathPoisoned)
            throw new AssertionError("UID-only death reached native fallback or disabled later PID events");
        observer.callbacksReady = false;
        observer.onProcessEvent("onProcessDied", 0, 10001, "dead", "true", 4);
        if (observer.gapCount != 1 || observer.fallbackCalls != 0)
            throw new AssertionError("bootstrap reconciliation was lost");
    }
'''
        with tempfile.TemporaryDirectory() as tmp:
            source = pathlib.Path(tmp) / 'ObserverIdentityBehavior.java'
            source.write_text(harness + callback + '\n}\n', encoding='utf-8')
            subprocess.run(['javac', source.name], cwd=tmp, check=True)
            subprocess.run(['java', 'ObserverIdentityBehavior'], cwd=tmp, check=True)

    def test_logd_bound_dispatch_is_independent_of_inflight_start(self):
        observer = (JAVA / 'ProcessObserverUtil.java').read_text(encoding='utf-8')
        start = observer.index('        private static ThreadPoolExecutor eventExecutor(')
        end = observer.index('        final Object transportLock', start)
        harness = r'''
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicBoolean;

class ObserverDispatchBehavior {
    static class GuardEvents {
        static final ThreadLocal<Boolean> prioritized = ThreadLocal.withInitial(() -> false);
        static void prioritizeLeafEventThread() { prioritized.set(true); }
    }
    final AtomicBoolean active = new AtomicBoolean(true);
    final CountDownLatch startEntered = new CountDownLatch(1);
    final CountDownLatch releaseStart = new CountDownLatch(1);
    final CountDownLatch boundDelivered = new CountDownLatch(1);
    final CountDownLatch gapDelivered = new CountDownLatch(1);
    final CountDownLatch errorReconciled = new CountDownLatch(1);
    final AtomicBoolean simulateExit = new AtomicBoolean(true);
    final ExecutorService startEvents = eventExecutor("start", 1, 1, new ThreadPoolExecutor.AbortPolicy());
    final ExecutorService boundEvents = eventExecutor("bound", 1, 1, new ThreadPoolExecutor.AbortPolicy());
    final ExecutorService gapEvents = eventExecutor("gap", 1, 1, new ThreadPoolExecutor.DiscardPolicy());
    final Session session = new Session();

    String valueOfLineKey(String line, String key) {
        return line.substring(line.indexOf('=') + 1);
    }

    class Session {
        void signalProvider() {}
        final AtomicBoolean running = new AtomicBoolean(true);
        void logLine(String msg) {
            if (!msg.contains("LOGD_EVENT_FAILED")) throw new AssertionError(msg);
        }
        void reconcileAfterGap(String reason) {
            if (reason.equals("logd-event-failed")) errorReconciled.countDown();
            if (GuardEvents.prioritized.get()) throw new AssertionError("gap thread boosted");
            if ("logd-queue-overflow".equals(reason)) gapDelivered.countDown();
        }
        void onNativeLogdLine(String line) {
            if (GuardEvents.prioritized.get()) throw new AssertionError("observer thread boosted");
            if (line.endsWith("am_proc_bound")) {
                if (simulateExit.getAndSet(false)) throw new IllegalStateException("proc entry disappeared");
                boundDelivered.countDown();
                return;
            }
            startEntered.countDown();
            try {
                if (!releaseStart.await(5, TimeUnit.SECONDS))
                    throw new AssertionError("start handler not released");
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
    }

    public static void main(String[] args) throws Exception {
        ObserverDispatchBehavior fixture = new ObserverDispatchBehavior();
        try {
            fixture.dispatchLogdLine("CGFREEZER_LOGD_EVENT type=am_proc_start");
            if (!fixture.startEntered.await(2, TimeUnit.SECONDS))
                throw new AssertionError("start handler not reached");
            fixture.dispatchLogdLine("CGFREEZER_LOGD_EVENT type=am_proc_start");
            fixture.dispatchLogdLine("CGFREEZER_LOGD_EVENT type=am_proc_start");
            if (!fixture.gapDelivered.await(2, TimeUnit.SECONDS) || fixture.releaseStart.getCount() != 1)
                throw new AssertionError("overflow blocked the reader or skipped reconciliation");
            fixture.dispatchLogdLine("CGFREEZER_LOGD_EVENT type=am_proc_bound");
            if (!fixture.errorReconciled.await(2, TimeUnit.SECONDS))
                throw new AssertionError("observer failure must trigger reconciliation");
            fixture.dispatchLogdLine("CGFREEZER_LOGD_EVENT type=am_proc_bound");
            if (!fixture.boundDelivered.await(2, TimeUnit.SECONDS) || fixture.releaseStart.getCount() != 1)
                throw new AssertionError("bound waited on the start handler");
        } finally {
            fixture.releaseStart.countDown();
            fixture.startEvents.shutdownNow();
            fixture.boundEvents.shutdownNow();
            fixture.gapEvents.shutdownNow();
        }
    }
'''
        with tempfile.TemporaryDirectory() as tmp:
            source = pathlib.Path(tmp) / 'ObserverDispatchBehavior.java'
            source.write_text(harness + observer[start:end] + '\n}\n', encoding='utf-8')
            subprocess.run(['javac', source.name], cwd=tmp, check=True)
            subprocess.run(['java', 'ObserverDispatchBehavior'], cwd=tmp, check=True)

class ObserverPolicyTest(unittest.TestCase):
    def test_observer_freeze_retry_and_kill_policy(self):
        # Only Binder I/O and the owned-start boundary are doubled. The native
        # policy must retain a token even when observation after freeze fails.
        # Exercise the real start admission checks, stopping before any device I/O.
        admission = section(source("coordinator"), "fn start(\n", "    let clock = Instant::now();")
        admission += 'panic!("unexpected device I/O after observer collision") }\n'
        run_host(common().replace("pub struct Observer;", "pub struct Observer;pub(super) use super::events_fixture::owned;") + admission + module("policy") + r'''
thread_local!{
    static LOG:std::cell::RefCell<Vec<String>>=Default::default();
    static MODE:std::cell::Cell<&'static str>=std::cell::Cell::new("");
}
fn note(s:&str){LOG.with_borrow_mut(|v|v.push(s.into()));}
fn mode()->&'static str{MODE.with(|v|v.get())}
fn dex(op:&str,args:&[&str])->Out{
    if op=="audio"{return Ok((mode()=="audio").to_string());}
    assert_eq!(op,"observerFacts");
    assert!(STATE.get().is_none_or(|s|s.try_lock().is_ok()));
    note(args[0]);
    match args[0]{
        "snapshot" if mode()=="lost"=>Err(invalid()),
        "snapshot"=>Ok("false\t\ntop\nverify".into()),
        "coverage"=>Ok(if mode()=="gone"{"none"}else{"8"}.into()),
        "force"=>Ok((mode()!="force-failed").to_string()),
        _=>panic!()
    }
}
mod events_fixture{
    use super::*;
    pub(crate) fn owned(_: &State,_:i32,_:&str,p:i32)->bool{assert_eq!(p,8);mode()=="covered"}
}
mod actions{
    use super::*;
    pub(super) fn kill(_: &mut State,_:i32,_:&str,pid:i32,ms:i32,_:&str)->Out{
        assert_eq!((pid,ms),(-1,700));note("kill");Ok((mode()!="kill-failed").to_string())
    }
    pub(super) fn kill_ok(raw:&str)->bool{raw=="true"}
}
mod observer{
    use super::*;
    pub(super) fn start_guard(_: &mut State,id:i32,u:i32,pkg:&str,pid:i32,ms:i32,_:&str)->Out{
        assert_eq!((id,u,pkg,ms),(2,0,"example.app",1500));
        note(&format!("start{pid}"));
        let (status,token,reason)=match mode(){
            "uncertain"=>("failed",-1,"native_freeze_uncertain"),
            "rollback"=>("failed",47,"rollback_pending"),
            "lost"=>("ok",47,"ok"),
            "retry" if pid==-1=>("ok",48,"ok"),
            _=>("skipped",-1,"no_alive_pid"),
        };
        let mut r=result("cgroup-start",status=="ok",token,[0,0,0,0,-1],None,None);
        if status=="skipped"{r=r.replace("\tfailed\t1\t","\tskipped\t0\t");}
        Ok(format!("CGROUP_FREEZE_START_DONE reason={reason}\n{r}"))
    }
}
#[test]
fn observer_policy(){
    for (mode,header,steps) in [
        ("uncertain","-1\ttrue\tfalse","start7"),("rollback","47\ttrue\tfalse","start7"),
        ("lost","47\ttrue\tfalse","start7 snapshot"),
        ("gone","-1\tfalse\ttrue","start7 coverage"),("covered","-1\tfalse\ttrue","start7 coverage"),
        ("retry","48\tfalse\tfalse","start7 coverage start-1 snapshot"),
        ("fallback","-1\tfalse\tfalse","start7 coverage start-1 coverage force kill snapshot"),
        ("force-failed","-1\ttrue\tfalse","start7 coverage start-1 coverage force kill snapshot"),
        ("kill-failed","-1\ttrue\tfalse","start7 coverage start-1 coverage force kill snapshot"),
        ("audio","-1\ttrue\tfalse","start7 coverage start-1 coverage")
    ]{
        LOG.with_borrow_mut(|log|log.clear());MODE.with(|v|v.set(mode));
        let args="2 0 example.app 10001 guard-stop onProcessDied 7 8 false true live";
        let raw=policy::run(&args.split_whitespace().map(str::to_owned).collect::<Vec<_>>()).unwrap();
        assert_eq!(raw.lines().next(),Some(header),"{raw}");
        LOG.with_borrow(|log|assert_eq!(log.join(" "),steps,"{mode}"));
    }
}
''')

    def test_default_stop_and_explicit_respawn_guard(self):
        observer = (JAVA / 'ProcessObserverUtil.java').read_text(encoding='utf-8')
        controller = (ROOT / 'rust/src/runtime/controller.rs').read_text(encoding='utf-8')
        guard = (ROOT / 'rust/src/guard/guard_orchestrator.rs').read_text(encoding='utf-8')
        policy = guard[guard.index('impl Policy {'):guard.index('fn inactive(')]
        self.assertIn('acquire(job,self.pkg,self.label,"app",stage,kind)', ''.join(guard.split()).replace(',)', ')'))
        self.assertIn('_ => "guard-stop".into()', policy)
        self.assertIn('_ if batch && restore => "guard-stop:nologd".into()', policy)
        self.assertNotIn('"guard-stop-restricted"', policy)
        self.assertNotIn('"guard-stop-appops"', policy)
        self.assertIn('GuardEvents.call("observerAction",', observer)
        policy_body = section(observer, "private static GuardResult runGuardStopTracked(", "static String guardActionFacts(")
        self.assertNotIn("GuardEvents.start(", policy_body)
        self.assertNotIn("GuardEvents.killPackage(", policy_body)
        self.assertIn('"respawn-guard")?', ''.join(guard.split()).replace(',)', ')'))
        self.assertIn('ifprotect{"protect-writes"}', ''.join(guard.split()).replace(',)', ')'))
        self.assertNotIn('startIntegratedWakeBlockIfNeeded', observer)
        self.assertNotRegex(observer, r'AppWakeBlockUtil\.(?:start|hold)\(')
        self.assertNotRegex((JAVA / 'HiddenApiUtil.java').read_text(encoding='utf-8'), r'appWakeBlock(?:Start|Hold)')
        self.assertNotIn('_action="guard-stop-restricted"', controller)
        self.assertNotIn('_action="guard-stop-appops"', controller)
        self.assertIn('AppWakeBlockUtil.restorePersistedObserverToken(', observer)


class FreezeSchedulingTest(unittest.TestCase):
    def test_short_rename_never_retires_birth_watch(self):
        reader = (ROOT / "rust/src/runtime/task_rename_events.rs").read_text(encoding="utf-8")
        hint = reader.split('writeln!(out, "CGFREEZER_RENAME_CANDIDATE ', 1)[1].split("return Ok(())", 1)[0]
        self.assertIn("subscribe(&mut pending, switch, pid, birth, uid)", hint)
        self.assertNotRegex(hint, r"\.push\(|retired\s*=")
        self.assertIn("verified.push((pid, identity.start_time))", reader)
        self.assertRegex(reader, r"if verified\.contains\(&\(pid,\s*birth\)\)\s*\{\s*p\.state\s*=\s*WatchState::Delivered")


    def test_freeze_observers_leave_cpu_scheduling_to_android(self):
        rust = ROOT / "rust/src"
        for path in (rust / "bin/cgfreezer.rs", rust / "runtime/task_rename_events.rs",
                     rust / "storage/backup_uid_scope.rs", rust / "guard/cgroup_lease.rs",
                     GUARD / "coordinator.rs", *GUARD.glob("coord_*.rs"), JAVA / "GuardEvents.java", JAVA / "ProcessObserverUtil.java"):
            with self.subTest(source=path.name):
                self.assertNotRegex(path.read_text(encoding="utf-8"),
                    r"\b(?:setpriority|sched_set(?:affinity|scheduler|attr|param)|nice|"
                    r"setThreadPriority|setPriority)\s*\(|\b(?:renice|taskset)\b")


if __name__ == '__main__':
    unittest.main()
