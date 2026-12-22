"""Run production restore decisions against an isolated Binder/shell double."""
import os
import pathlib
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
DEX = ROOT / "dex/app/src/main/java/com/xayah/dex"


def method(src, name):
    start = src.index(name)
    start = src.rindex("\n", 0, start)
    return src[start:src.index("\n    }", start) + 6]


class RestoreTest(unittest.TestCase):
    def test_dex_rust_summary_contract(self):
        dex = (DEX / "BatchResultFiles.java").read_text(encoding="utf8")
        rust = (ROOT / "rust/src/android/clean_batch.rs").read_text(encoding="utf8")
        fixture = rust.split("fn dex_wire_fixture()", 1)[1].split("SBRESULT", 1)[1].split('"', 1)[0]
        expected = ("SBRESULT" + fixture).encode().decode("unicode_escape").encode()
        code = """class Wire {
            String kind="verify";
            int total=10, ok=1, vendor=2, warn=3, failed=4, restored=5, same=6, ssaidFailed=7, checked=8;
            public static void main(String[] args) { System.out.print(new Wire().summary(1)); }
        """ + method(dex, "String summary(int code)") + "}"
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / "Wire.java"
            path.write_text(code, encoding="utf8")
            self.assertEqual(subprocess.check_output(["java", str(path)]), expected)

    def test_legacy_wifi_ip_preflight(self):
        src = (DEX / "NetworkUtil.java").read_text(encoding="utf8")
        facts = (DEX / "DeviceFactsUtil.java").read_text(encoding="utf8")
        build = (ROOT / "dex/app/build.gradle.kts").read_text(encoding="utf8")
        version = build.split('com.google.code.gson:gson:')[1].split('"')[0]
        jar = ROOT / "dex/third_party/maven/com/google/code/gson/gson" / version / f"gson-{version}.jar"
        code = """
import java.util.*;
import com.google.gson.*;
class LegacyIp {
    static class Build { static class VERSION { static int SDK_INT=28; } }
    static class WifiConfiguration {
        static class KeyMgmt {static int WPA_PSK=1;}
        String SSID="lab", FQDN, preSharedKey="0123456789";
        BitSet allowedKeyManagement=new BitSet();
        static class Ip { String ipAssignment="DHCP", proxySettings="NONE"; }
        Ip mIpConfiguration=new Ip();
        WifiConfiguration() { allowedKeyManagement.set(1); }
    }
    static class WifiRecord {
        WifiConfiguration network;
        JsonArray keyManagementNames;
    }
    static Gson wifiGson() {return new Gson();}
""" + method(src, "boolean plainPsk(") + method(src, "boolean useLegacyDefault(") + method(src, "boolean verifiableIp(") + method(src, "String prepareSecurity(") + method(facts, "String join(") + """
""" + method(src, "void legacyPskDefaults(") + """
    static boolean equivalent(String before,String after) {
        JsonObject a=JsonParser.parseString(before).getAsJsonObject();
        JsonObject b=JsonParser.parseString(after).getAsJsonObject();
        legacyPskDefaults(a,b);
        return a.equals(b);
    }
    static boolean admitted(String json) {
        WifiRecord r=new WifiRecord();
        JsonObject row=JsonParser.parseString(json).getAsJsonObject();
        if(useLegacyDefault(row)) row.remove("mIpConfiguration");
        r.network=wifiGson().fromJson(row,WifiConfiguration.class);
        return prepareSecurity(r,new String[]{"NONE","WPA_PSK"},false)==null;
    }
    public static void main(String[] args) {
        String ip="{'mIpConfiguration':{'ipAssignment':'UNASSIGNED','proxySettings':'UNASSIGNED'},'allowedGroupMgmtCiphers':[],'allowedSuiteBCiphers':[]}";
        String observed="{'mIpConfiguration':{'ipAssignment':'DHCP','proxySettings':'NONE'},'allowedGroupMgmtCiphers':[1],'allowedSuiteBCiphers':[1]}";
        assert equivalent(ip,observed);
        assert !equivalent(ip,observed.replace("DHCP","STATIC"));
        assert !equivalent(ip,observed.replace("NONE","PAC"));
        assert !equivalent(ip,observed.replace("[1]","[0,1]"));
        assert !equivalent(ip,observed.replace("DHCP','proxySettings","DHCP','other':1,'proxySettings"));
        assert !equivalent(ip.replace("[]","[0,1]"),observed);
        assert admitted("{}");
        assert admitted("{'mIpConfiguration':null}");
        assert !admitted("{'mIpConfiguration':{'ipAssignment':null,'proxySettings':null}}");
        assert admitted("{'mIpConfiguration':{'ipAssignment':'DHCP','proxySettings':'NONE'}}");
        assert join(null).isEmpty();
        assert join(new String[]{null,"arm64-v8a","",null,"armeabi-v7a"}).equals("arm64-v8a,armeabi-v7a");
    }
}
"""
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "LegacyIp.java"
            path.write_text(code, encoding="utf8")
            subprocess.run(["javac", "-proc:none", "-cp", str(jar), str(path)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp + os.pathsep + str(jar), "LegacyIp"], check=True)
        restore = src[src.index("private static String restoreCore("):]
        before_add = restore[:restore.index("wifiManager.addNetwork(network)")]
        self.assertIn("prepareSecurity(record, known, supportsSae)", before_add)
        self.assertIn("record.defaultIp || !verifiableIp(prior)", before_add)
        self.assertIn("!samePsk(network, after)", restore)

    def test_legacy_wifi_identity(self):
        src = (DEX / "NetworkUtil.java").read_text(encoding="utf8")
        code = """
import java.util.*;
class Legacy {
    static class WifiConfiguration {
        static class KeyMgmt {static int WPA_PSK=1;}
        static class AuthAlgorithm {static int OPEN=0;}
        String SSID="lab", FQDN, preSharedKey;
        BitSet allowedKeyManagement=new BitSet();
    }
""" + method(src, "boolean plainPsk(") + method(src, "boolean defaultAuth(") + method(src, "WifiConfiguration existingPsk(") + """
    public static void main(String[] args) {
        WifiConfiguration x=new WifiConfiguration();
        x.allowedKeyManagement.set(1);
        assert !plainPsk(x);
        x.preSharedKey="*"; assert !plainPsk(x);
        x.preSharedKey="0123456789"; assert plainPsk(x);
        x.allowedKeyManagement.set(8); assert !plainPsk(x);
        x.allowedKeyManagement.clear(8);
        BitSet auth=new BitSet(); assert defaultAuth(auth);
        auth.set(0); assert defaultAuth(auth);
        auth.set(1); assert !defaultAuth(auth);
        WifiConfiguration alt=new WifiConfiguration();
        alt.allowedKeyManagement.set(8);
        assert existingPsk(List.of(alt,x),x)==x;
        assert existingPsk(List.of(alt),x)==null;
        try { existingPsk(List.of(x,x),x); throw new AssertionError(); }
        catch (IllegalStateException expected) {}
    }
}
"""
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "Legacy.java"
            path.write_text(code, encoding="utf8")
            subprocess.run(["javac", str(path)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp, "Legacy"], check=True)

    def test_idle_and_modes(self):
        src = (DEX / "AppStateEngine.java").read_text(encoding="utf8")
        with tempfile.TemporaryDirectory() as tmp:
            code = r"""
import java.util.*;
class Check {
    enum IdleResult { SAME, MATCHED, UNKNOWN, MISMATCH }
    static int reads,writes,commands,rc;
    static boolean live,fail,ignore,reject,unknown;
    static class HiddenApiServices {
        static Object deviceIdle(){return new Object();}
    }
    static class HiddenApiReflection {
        static class Call {
            String op;
            Call(String name, String pkg){op=name;}
        }
        static Object callRequired(Object o, Call call) throws Exception {
            if(fail) throw new NoSuchMethodException();
            writes++;
            if(reject) return false;
            if(!ignore) live=call.op.startsWith("add");
            return true;
        }
    }
    static int runShellCommand(String... args){commands++; return rc;}
    static Set<String> getDeviceIdleWhitelist(){
        if(++reads>1 && unknown) return null;
        return live?Collections.singleton("org.test"):Collections.emptySet();
    }
    static class JsonElement {
        String value;
        JsonElement(String v){value=v;}
        boolean isJsonNull(){return value==null;}
        boolean isJsonPrimitive(){return !isJsonNull();}
        JsonElement getAsJsonPrimitive(){return this;}
        boolean isNumber(){return !value.startsWith("s");}
        String getAsString(){return value;}
    }
    static class JsonObject extends HashMap<String,JsonElement>{}
""" + src[src.index("    private static final java.util.regex.Pattern IDLE_PACKAGE"):
          src.index("    private static Set<String> getDeviceIdleWhitelist()")] + "".join(
                method(src, name) for name in [
                    "IdleResult setDeviceIdleWhitelist(", "boolean recordedModes(",
                    "boolean optionalMode(", "boolean validMode("]) + r"""
    public static void main(String[] args) throws Exception {
        String rows="system-excidle,org.a,9\r\nsystem,android,1000\nuser,org.b,12345\nuser,org.b,12345\n";
        assert parseDeviceIdleWhitelist(rows).equals(Set.of("android","org.b"));
        assert parseDeviceIdleWhitelist(rows+"system,org.a,9\n").size()==3;
        assert parseDeviceIdleWhitelist("system-excidle,org.a,9\n").isEmpty();
        for(String id:new String[]{"0","99999","1010034","2147483646"})
            assert parseDeviceIdleWhitelist("user,org.a,"+id+"\n").contains("org.a");
        for(String id:new String[]{"2147483647","2147483648","99999999999","-1","+2","1x"})
            assert parseDeviceIdleWhitelist("user,org.a,"+id+"\n")==null;
        for(String s:new String[]{"","unknown,a,1\n","system,android,1","user,a,\n",rows+"garbage\n"})
            assert parseDeviceIdleWhitelist(s)==null;
        String p="org.test";
        try{setDeviceIdleWhitelist("org.te st",true);throw new AssertionError();}
        catch(IllegalArgumentException expected){}
        assert reads==0;
        assert setDeviceIdleWhitelist(p,false)==IdleResult.SAME && reads==1 && writes==0;
        reads=0;
        assert setDeviceIdleWhitelist(p,true)==IdleResult.MATCHED && reads==2 && writes==1;
        ignore=true;
        assert setDeviceIdleWhitelist(p,false)==IdleResult.MISMATCH && writes==2;
        unknown=true;reads=0;
        assert setDeviceIdleWhitelist(p,false)==IdleResult.UNKNOWN && reads==2 && writes==3;
        unknown=false;reject=true;
        try{setDeviceIdleWhitelist(p,false);throw new AssertionError();}
        catch(IllegalStateException expected){}
        assert writes==4 && commands==0;
        fail=true;
        assert setDeviceIdleWhitelist(p,false)==IdleResult.MISMATCH && commands==1;
        rc=124;
        assert setDeviceIdleWhitelist(p,false)==IdleResult.UNKNOWN && commands==2;
        for(String key:new String[]{"mode","appOpMode"}){
            JsonObject row=new JsonObject();
            assert !recordedModes(row,key);
            for(String scope:new String[]{"uidMode","packageMode"}){
                for(int m=0;m<5;m++){
                    row.put(key,new JsonElement(""+m));row.put(scope,new JsonElement(""+m));
                    assert recordedModes(row,key);
                }
                for(String bad:new String[]{"5","-1","99","0.1","s0"}){
                    row.put(scope,new JsonElement(bad));assert !recordedModes(row,key);
                }
                row.put(scope,new JsonElement(null));assert recordedModes(row,key);
            }
        }
    }
}
"""
            path = pathlib.Path(tmp) / "Check.java"
            path.write_text(code, encoding="utf8")
            subprocess.run(["javac", "-encoding", "UTF-8", str(path)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp, "Check"], check=True)

    def test_fresh_ssaid(self):
        src = (DEX / "SsaidUtil.java").read_text(encoding="utf8")
        code = """
import java.util.*;
class Recovery {
""" + method(src, "String rollbackBaseline(") + """
    public static void main(String[] args) {
        assert rollbackBaseline(null, "desired").equals("desired");
        assert rollbackBaseline("prior", "desired").equals("prior");
    }
}
"""
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "Recovery.java"
            path.write_text(code, encoding="utf8")
            subprocess.run(["javac", str(path)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp, "Recovery"], check=True)
        self.assertIn("checkDefault && !matchesAndroidDefault(", src)
        self.assertIn("if (!checkDefault && current != null && !current.equals(claim.before))", src)

    def test_stale_socket(self):
        # Exercise the actual coordinator gate and transport fallback. Simulate
        # both a pre-send connect failure and a failure after the first write.
        guard = ROOT / 'rust/src/guard'
        service = (guard / 'coord_service.rs').read_text(encoding='utf8')
        client = (guard / 'scope_client.rs').read_text(encoding='utf8')

        def section(text, start, end):
            begin = text.index(start)
            return text[begin:text.index(end, begin)]

        fixture = r'''
use std::{io::{self,ErrorKind},sync::atomic::{AtomicUsize,Ordering},time::{Duration,Instant}};
type Out=io::Result<String>;
struct Entry;
struct Stream;
impl Stream{ fn as_raw_fd(&self)->i32{42} }
static MODE:AtomicUsize=AtomicUsize::new(0);
static READS:AtomicUsize=AtomicUsize::new(0);
static SENDS:AtomicUsize=AtomicUsize::new(0);
static IDENTITIES:AtomicUsize=AtomicUsize::new(0);
fn invalid()->io::Error{ErrorKind::InvalidData.into()}
fn endpoint()->Out{Ok("fixture".into())}
use std::{fmt::Write,path::{Path,PathBuf},sync::OnceLock};
impl Entry{ fn encode(&self)->String{panic!("unexpected row")} }
fn require(ok:bool)->io::Result<()>{if ok{Ok(())}else{Err(invalid())}}
static PEER:OnceLock<(i32,i64)>=OnceLock::new();
fn pinned(pid:i32,birth:i64)->bool{pid==23 && birth==42 && MODE.load(Ordering::SeqCst)==5}
fn checked()->io::Result<PathBuf>{Ok(PathBuf::from("fixture"))}
mod freezer_sessions {
    use super::*;
    pub const NAME:&str="test.state";
    pub fn transaction(_:&Path,s:&str)->Out{
        assert_eq!(s,"SESSION_V1 OPEN\n.\n");
        Ok("local".to_owned())
    }
}
mod unixsock{
    use super::*;
    pub(super) fn connect_unix_socket_timeout(_:&str,_:Option<Duration>)->io::Result<Stream>{
        match MODE.load(Ordering::SeqCst){
            0|4=>Err(ErrorKind::ConnectionRefused.into()),
            1=>Err(ErrorKind::NotFound.into()),
            2=>Err(ErrorKind::PermissionDenied.into()),
            _=>Ok(Stream)
        }
    }
}
mod cgfreezer{
    use super::*;
    pub(super) fn root_peer_pid(fd:i32)->Option<i32>{assert_eq!(fd,42);Some(23)}
    pub(crate) mod local_core{
        pub fn installed()->bool{false}
        pub fn live()->bool{false}
        pub fn call(_: &str,_:&[u8],_:std::time::Instant)->std::io::Result<Vec<u8>>{unreachable!()}
    }
    pub(super) fn standalone_leases(_:&str)->String{
        READS.fetch_add(1,Ordering::SeqCst);
        "SESSION_OK\nfalse\nSESSION_END\n".to_owned()
    }
}
mod scope{
    use super::*;
    fn identity(_:&str)->io::Result<Option<(u64,u64)>>{
        let n=IDENTITIES.fetch_add(1,Ordering::SeqCst);
        Ok(Some((1,if MODE.load(Ordering::SeqCst)==4{n as u64}else{2})))
    }
    fn exchange(_:Stream,_:&[u8],_:Instant)->io::Result<Vec<u8>>{
        SENDS.fetch_add(1,Ordering::SeqCst);
        Err(ErrorKind::UnexpectedEof.into())
    }
''' + section(client,'const QUERY:', 'pub(crate) fn socket(') + section(client,'fn remaining(', 'fn identity(') + section(client,'fn request(', 'fn admit(') + section(client,'pub(crate) fn leases(', '#[cfg(test)]') + r'''
    pub(super) fn try_raw(raw:&[u8])->io::Result<Vec<u8>>{
        request("fixture",raw,&mut None,Instant::now()+TIMEOUT)
    }
}

''' + section(service, 'fn encoded(', 'pub(super) fn frame(') + section(service, 'pub(super) fn journal(', 'fn write_frame(').replace('pub(super) fn journal(', 'fn journal(').replace('super::super::freezer_sessions', 'freezer_sessions') + r'''
#[test]
fn only_exact_lease_reads_may_fall_back(){
    PEER.set((23,42)).unwrap();
    for mode in 0..=4{
        MODE.store(mode,Ordering::SeqCst);
        READS.store(0,Ordering::SeqCst);
        if mode<2{assert_eq!(journal("LEASES",&[]).unwrap(),"false");}
        else{assert!(journal("LEASES",&[]).is_err());}
        assert!(journal("LEASES",&[Entry]).is_err());
        for op in ["DEL 1","LEASES extra","LEASES\nextra","ADD 1","READ"]{
            assert!(journal(op,&[]).is_err());
        }
        for op in ["SESSION_V1 DEL 1","SESSION_V1 LEASES extra","THAW_SESSION 1","FREEZE_SESSION 1"]{
            assert!(scope::try_raw(format!("{op}\n.\n").as_bytes()).is_err());
        }
        assert_eq!(READS.load(Ordering::SeqCst),usize::from(mode<2));
    }
    MODE.store(5,Ordering::SeqCst);
    assert_eq!(journal("OPEN",&[]).unwrap(),"local");
    assert_eq!(SENDS.load(Ordering::SeqCst),5);
}
'''
        with tempfile.TemporaryDirectory() as tmp:
            exe = pathlib.Path(tmp) / 'stale.exe'
            subprocess.run(['rustc', '--edition=2021', '--test', '-', '-o', exe], check=True, input=fixture.encode())
            subprocess.run([exe], check=True, cwd=tmp)

    def test_publish_guards(self):
        src = (DEX / "SsaidUtil.java").read_text(encoding="utf8")
        body = method(src, "SsaidWriteResult writeLocked(")
        offset = 0
        for token in ("sameInstall(", "stable(file, generation)", "already-matches",
                      "deferUntilExplicitPersistLocked", "stageLocked", "validMetadata(ready)",
                      "sameInstall(", "stable(file, generation)", "Os.rename(", "STATE_CACHE.remove",
                      "getSettingsStateHolder(", "snapshot.equals(", "stable(file, published)",
                      "rememberSafely("):
            offset = body.index(token, offset) + len(token)
        self.assertNotIn("persistSyncLocked", body)


    def test_uid_scope_and_signing_history(self):
        src = (DEX / "AppStateEngine.java").read_text(encoding="utf8")
        code = """
import java.util.*;
class CheckIdentity {
    private enum UidScope { EXCLUSIVE, SHARED, UNKNOWN }
    static class PackageInfo {String sharedUserId="legacy";String packageName="app.example";PackageInfo applicationInfo=this;int uid=1012345;}
    static class PackageManager {
        String[] peers;
        String[] getPackagesForUid(int uid){assert uid==1012345;return peers;}
    }
""" + method(src, "UidScope classifyUid(") + method(src, "UidScope restoreUidScope(") + method(src, "boolean signingHistoryMatches(") + method(src, "boolean rotationProofMatches(") + """
    public static void main(String[] args) {
        String p="app.example";
        PackageManager pm=new PackageManager();PackageInfo info=new PackageInfo();
        assert restoreUidScope(pm,info)==UidScope.UNKNOWN;
        pm.peers=new String[]{p};
        assert restoreUidScope(pm,info)==UidScope.EXCLUSIVE;
        pm.peers=new String[]{p,"peer"};
        assert restoreUidScope(pm,info)==UidScope.SHARED;
        assert classifyUid(p,new String[]{p})==UidScope.EXCLUSIVE;
        assert classifyUid(p,new String[]{"sibling",p})==UidScope.SHARED;
        for(String[] names:new String[][]{null,{},{"sibling"},{null},{p,""}})
            assert classifyUid(p,names)==UidScope.UNKNOWN;
        String a="a".repeat(64), b="b".repeat(64), c="c".repeat(64);
        String ab=a+","+b, ba=b+","+a, ac=a+","+c;
        assert !signingHistoryMatches(a,a+",bad",false);
        assert signingHistoryMatches(a,ab,false);
        assert rotationProofMatches(List.of(a,b),a,b,a,ab);
        assert rotationProofMatches(List.of(a,b),a,b,a,b);
        assert !rotationProofMatches(List.of(a,b),a,b,a,a);
        assert !rotationProofMatches(List.of(a,b),a,b,c,ab);
        assert !rotationProofMatches(List.of(a,b),a,c,a,ab);
        assert !rotationProofMatches(List.of(a,c,b),a,b,a,ab);
        assert !rotationProofMatches(List.of(a,b,b),a,b,a,b);
        assert signingHistoryMatches(b,ab,false);
        assert signingHistoryMatches(ab,ab+","+c,false);
        assert !signingHistoryMatches(ab,a,false);
        assert !signingHistoryMatches(ac,ab,false);
        assert !signingHistoryMatches(ba,ab,false);
        assert !signingHistoryMatches(a,ab,true);
        assert signingHistoryMatches(ba,ab,true);
        assert !signingHistoryMatches(a+","+a,ab,true);
        assert !signingHistoryMatches(ac,ab,true);
        for(String bad:new String[]{"",",",a+",",a.substring(1),c})
            assert !signingHistoryMatches(bad,ab,false);
    }
}
"""
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "CheckIdentity.java"
            path.write_text(code, encoding="utf8")
            subprocess.run(["javac", "-encoding", "UTF-8", str(path)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp, "CheckIdentity"], check=True)

    def test_pill_handoff_is_scoped_to_job(self):
        app = ROOT / "webview/app/src/main/java"
        console = (app / "NativeConsolePage.kt").read_text(encoding="utf8")
        body = console.split("private fun pushOverlaySnapshot()", 1)[1]
        self.assertLess(body.index("!TaskOverlayState.dismissed(session.appContext, pillJob)"),
                        body.index('post("pill-visibility","background")'))
        state = (app / "TaskOverlayService.kt").read_text(encoding="utf8")
        self.assertIn("dismissedJob == job", state)
        provider = (app / "WorkNotificationProvider.java").read_text(encoding="utf8")
        self.assertIn('case "live-dismissed":', provider)
        route = method((DEX / "RootLiveUpdates.java").read_text(encoding="utf8"),
                       "void routePill(")
        self.assertLess(route.index("show && !pillRequested"), route.index('call("live-dismissed"'))
        self.assertLess(route.index('call("live-dismissed"'), route.index("new DaemonTaskPill"))

    def test_policy_round_trip_and_batch_counts(self):
        src = (DEX / "AppStateEngine.java").read_text(encoding="utf8")
        net = (DEX / "UidNetworkBlockUtil.java").read_text(encoding="utf8")
        for path in ("meteredBackgroundPolicy", "bindAppWidget", "android.permission.BIND_APPWIDGET"):
            self.assertIn(path, src)
        self.assertIn("verifyExpected != null && jsonIsNull(verifyExpected.get(key))", src)
        self.assertIn("if (jsonIsNull(value)) continue;", src)
        self.assertNotIn("shared UID: preserved", src)
        self.assertIn('copyJsonMember(install, compact, "multipleSigners")', src)
        self.assertIn('readWidget(service, pkg, userId) != current', src)
        code = """
package com.xayah.dex;
import java.io.*;
import com.google.gson.*;
import java.util.Properties;
import java.nio.file.Files;
class PolicyCheck {
    static int policy=262144,writes;
    static boolean widget,pending,locked,ignore;
    public static int POLICY_ALLOW_METERED_BACKGROUND=4, POLICY_REJECT_METERED_BACKGROUND=1;
    static class UidPolicyLock implements AutoCloseable {
        static UidPolicyLock acquire(int uid){locked=true;return new UidPolicyLock();}
        public void close(){locked=false;}
    }
    static File journal;
    static void requireNoOverlappingUid(int uid,Object o,String readOnlyPolicy)throws IOException{
        assert locked;if(pending)throw new IOException();
        if(journal!=null)checkPendingOwner(uid,journal,readOnlyPolicy);
    }
    static Object netPolicyService(){return new Object();}
    static class Context {static String APPWIDGET_SERVICE="appwidget";}
    static class HiddenApiServices {static Object interfaceService(String a,String b){return new Object();}}
    static class HiddenApiReflection {
        static Class<?> classForNameCached(String name){return PolicyCheck.class;}
        static Object invokeFlexible(Object svc,String method,Object... args){
            if(method.contains("UidPolicy")){assert locked && (int)args[0]==1012345;}
            else {assert args[0].equals("test.pkg") && (int)args[1]==10;}
            switch(method){
                case "getUidPolicy":return policy;
                case "setUidPolicy":writes++;if(!ignore)policy=(int)args[1];return null;
                case "hasBindAppWidgetPermission":return widget;
                case "setBindAppWidgetPermission":writes++;if(!ignore)widget=(boolean)args[2];return null;
                default:throw new AssertionError();
            }
        }
    }
""" + "".join(method(net, m) for m in (
            "int parseInt(", "String sanitize(", "String safePackage(", "String safeFilePart(",
            "int namedOwner(", "void checkPendingOwner(", "int readPolicy(", "String meteredName(",
            "String meteredPolicy(")) + method(src,"boolean readWidget(") + method(src,"String widgetPolicy(") + """
    public static void main(String[] args)throws Exception{
        int uid=1012345;
        assert meteredPolicy(uid,null,null).equals("default");
        assert meteredPolicy(uid,"allow",()->true).equals("restored") && policy==262148;
        assert meteredPolicy(uid,"allow",null).equals("same");
        assert meteredPolicy(uid,"reject",()->true).equals("restored") && policy==262145;
        assert meteredPolicy(uid,"default",()->true).equals("restored") && policy==262144;
        pending=true;
        for(String v:new String[]{null,"reject"})try{meteredPolicy(uid,v,()->true);throw new AssertionError();}catch(IOException ok){}
        pending=false;
        journal=new File(args[0],"unb91_u10_uid1012346_example.other.properties");
        String other="schema=speedbackup.uid_net_block.persistent.v1\\ntoken=91\\nuser=10\\npackage=example.other\\n";
        policy=262145;
        for(String bad:new String[]{"","uid=garbage\\n","uid=2147483648\\n"}){
            Files.writeString(journal.toPath(),other+bad);
            assert meteredPolicy(uid,null,null).equals("reject");
            assert meteredPolicy(uid,"reject",null).equals("same");
            try{meteredPolicy(uid,"allow",()->true);throw new AssertionError();}
            catch(IOException e){assert e.getMessage().contains(journal.getName());}
            try{checkPendingOwner(uid+1,journal,"reject");throw new AssertionError();}catch(IllegalStateException ok){}
        }
        Files.writeString(journal.toPath(),other+"uid="+uid);
        try{meteredPolicy(uid,null,null);throw new AssertionError();}catch(IllegalStateException ok){}
        for(String corrupt:new String[]{"",other.replace("user=10","user=0"),other.replace("example.other","other.pkg"),
                "uid=1012346\\ninvalid="+(char)92+"uZZZZ"}){
            Files.writeString(journal.toPath(),corrupt);
            for(int marked:new int[]{262145,262148}){
                policy=marked;
                for(String expected:new String[]{null,"reject","allow"})try{
                    meteredPolicy(uid,expected,()->true);throw new AssertionError();
                }catch(IOException e){assert e.getMessage().contains(journal.getName());}
            }
            policy=262144;
            assert meteredPolicy(uid,null,null).equals("default");
            assert meteredPolicy(uid,"default",null).equals("same");
            try{meteredPolicy(uid,"reject",()->true);throw new AssertionError();}catch(IOException ok){}
        }
        Files.writeString(journal.toPath(),"uid="+uid);
        try{meteredPolicy(uid,null,null);throw new AssertionError();}catch(IllegalStateException ok){}
        journal=null;
        try{meteredPolicy(uid,"reject",()->false);throw new AssertionError();}catch(IOException ok){}
        assert !locked && writes==3;
        assert widgetPolicy("test.pkg",10,true,()->true).equals("restored");
        assert widgetPolicy("test.pkg",10,true,null).equals("same") && writes==4;
        ignore=true;
        try{widgetPolicy("test.pkg",10,false,()->true);throw new AssertionError();}catch(IllegalStateException ok){}
        try{meteredPolicy(uid,"allow",()->true);throw new AssertionError();}catch(IOException ok){}
        for(String action:new String[]{"skipped_shared_uid","skipped_uid_unavailable","denied"}){
            boolean denied=action.equals("denied");
            JsonObject row=new JsonObject(),item=new JsonObject(),result=new JsonObject();
            result.addProperty("name",denied?"PERMISSION_DENIED":"PARTIAL");
            row.add("result",result);item.add("result",result);
            item.addProperty("category","uidScope");item.addProperty("action",action);
            JsonArray items=new JsonArray();items.add(item);row.add("items",items);
            BatchResultFiles batch=new BatchResultFiles(false);batch.accept(row);
            assert batch.warn==(denied?0:1) && batch.failed==(denied?1:0);
            assert batch.powerProblems==(action.equals("skipped_shared_uid")?0:1);
        }
    }
}
"""
        version = (ROOT / "dex/gradle/libs.versions.toml").read_text().split('gson = "')[1].split('"')[0]
        jar = next((ROOT / "dex/third_party/maven").rglob(f"gson-{version}.jar"))
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "PolicyCheck.java"
            path.write_text(code, encoding="utf8")
            subprocess.run(["javac", "-encoding", "UTF-8", "-cp", str(jar), "-d", tmp,
                            str(DEX / "BatchResultFiles.java"), str(path)], check=True)
            subprocess.run(["java", "-ea", "-cp", tmp + os.pathsep + str(jar),
                            "com.xayah.dex.PolicyCheck", tmp], check=True)

    def test_scheduled_live_updates(self):
        view = (ROOT / "webview/app/src/main/java/NativeScheduleView.kt").read_text(encoding="utf8")
        self.assertIn("if (LiveUpdateNotifier.isSupported())", view)
        self.assertIn('.put("liveUpdates", liveUpdates)', view)
        schedule = (ROOT / "rust/src/runtime/schedule.rs").read_text(encoding="utf8")
        self.assertIn('fs::write(dir.join("live-off")', schedule)
        self.assertIn('SPEEDBACKUP_SCHEDULE_LIVE', schedule)
        live = (ROOT / "rust/src/ui/console_live.rs").read_text(encoding="utf8")
        self.assertIn('"scheduleLive":{schedule_live}', live)
        root = (DEX / "RootLiveUpdates.java").read_text(encoding="utf8")
        self.assertIn('first.optBoolean("scheduleLive", true)', root)
        self.assertLess(root.index('pillEnabled = options.getBoolean("pill")'), root.index('if(!scheduleLive'))
