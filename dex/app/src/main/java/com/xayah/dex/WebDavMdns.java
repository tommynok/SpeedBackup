package com.xayah.dex;

import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;

/** DNS-SD hints over legacy unicast replies, usable from app_process without a Context. */
final class WebDavMdns {
    static final String HTTP="_webdav._tcp.local.", HTTPS="_webdavs._tcp.local.";
    static final class Service {
        String target, path="/", type;
        int port;
    }
    static final class Cache {
        final Map<String,Service> services=new HashMap<>();
        final Map<String,Set<String>> addresses=new HashMap<>();
        final Set<String> asked=new HashSet<>();
        Service service(String n) throws IOException {
            if(services.size()>=64&&!services.containsKey(n))return null;
            return services.computeIfAbsent(n,k->new Service());
        }
        void accept(byte[] packet) throws IOException {
            Reader r=new Reader(packet);
            r.u16();int flags=r.u16(), questions=r.u16(), records=r.u16()+r.u16()+r.u16();
            if((flags&0x800f)!=0x8000 || questions>32 || records>128) return;
            for(int i=0;i<questions;i++){r.name();r.u16();r.u16();}
            for(int i=0;i<records;i++) {
                String name=r.name().toLowerCase(Locale.ROOT);int type=r.u16(), cls=r.u16();long ttl=r.u32();int len=r.u16(), end=r.pos+len;
                if(end>packet.length)throw new EOFException();
                if((cls&0x7fff)==1 ) {
                    if(type==12&&(name.equals(HTTP)||name.equals(HTTPS))) {
                        String instance=r.name().toLowerCase(Locale.ROOT);
                        if(instance.endsWith("."+name)) {
                            if(ttl==0){services.remove(instance);asked.remove(instance);}
                            else { Service known=service(instance); if(known!=null)known.type=name; }
                        }
                    } else if(type==33&&(name.endsWith("."+HTTP)||name.endsWith("."+HTTPS))) {
                        r.u16();r.u16();int port=r.u16();String target=r.name().toLowerCase(Locale.ROOT);
                        if(ttl==0){
                            Service old=services.get(name);
                            if(old!=null && old.port==port && target.equals(old.target)){old.target=null;old.port=0;asked.remove(name);}
                        }else{Service s=service(name);if(s!=null){s.port=port;s.target=target;}}
                    } else if(type==16&&(name.endsWith("."+HTTP)||name.endsWith("."+HTTPS))) {
                        while(r.pos<end) {
                            int n=r.u8();if(r.pos+n>end)throw new IOException("TXT length");
                            String txt=new String(packet,r.pos,n,StandardCharsets.UTF_8);r.pos+=n;
                            if(txt.startsWith("path=")) {try{String path=WebDavDiscoveryUtil.validPath(txt.substring(5));
                                if(ttl>0){Service known=service(name);if(known!=null)known.path=path;}
                                else if(services.containsKey(name)&&path.equals(services.get(name).path))services.get(name).path="/";}catch(IllegalArgumentException ignored){}}
                        }
                    } else if(type==1&&len==4) {
                        String ip=WebDavDiscoveryUtil.ipv4(r.u32());
                        if(ttl==0){
                            Set<String> ips=addresses.get(name);
                            if(ips!=null && ips.remove(ip) && ips.isEmpty()){addresses.remove(name);asked.remove(name);}
                        }else if(addresses.size()<128||addresses.containsKey(name))addresses.computeIfAbsent(name,k->new HashSet<>()).add(ip);
                    }
                }
                if(r.pos>end)throw new IOException("DNS RDATA overrun");r.pos=end;
            }
        }
        List<WebDavDiscoveryUtil.Endpoint> endpoints(Link link) {
            List<WebDavDiscoveryUtil.Endpoint> out=new ArrayList<>();
            for(Service s:services.values()) {
                if(s.type==null||s.target==null||s.port<=0)continue;
                for(String ip:addresses.getOrDefault(s.target,Collections.emptySet())) if(link.contains(ip))
                    out.add(new WebDavDiscoveryUtil.Endpoint(ip,s.port,s.type.equals(HTTPS)?"https":"http",s.path,"mdns",link));
            }
            return out;
        }
    }
    static final class Link {
        final NetworkInterface ni;
        final InetAddress local;
        final long network, mask;
        final Set<String> requested;
        Link(NetworkInterface ni,InetAddress local,int prefix,Set<String> requested) {
            this.ni=ni;this.local=local;this.requested=requested;
            mask=(0xffffffffL<<(32-prefix))&0xffffffffL;
            network=WebDavDiscoveryUtil.ipNumber(local.getHostAddress())&mask;
        }
        boolean contains(String ip) {
            if(ip.indexOf(':')>=0)return false;
            long value=WebDavDiscoveryUtil.ipNumber(ip);
            return WebDavDiscoveryUtil.lan(value) && (value&mask)==network && (requested==null||requested.contains(ip));
        }
    }
    static List<WebDavDiscoveryUtil.Endpoint> discover(Set<String> requested,int ms) {
        List<Link> interfaces=new ArrayList<>();
        String policy=System.getenv("SPEEDBACKUP_MDNS_INTERFACES");
        try {
            for(NetworkInterface ni:Collections.list(NetworkInterface.getNetworkInterfaces())) {
                if(!ni.isUp()||ni.isLoopback()||ni.isPointToPoint()||!ni.supportsMulticast())continue;
                if(policy!=null && !Arrays.asList(policy.split(",")).contains(ni.getName()))continue;
                for(InterfaceAddress ia:ni.getInterfaceAddresses()) {
                    int prefix=ia.getNetworkPrefixLength();
                    if(ia.getAddress() instanceof Inet4Address && prefix>=0 && prefix<=32 &&
                        WebDavDiscoveryUtil.lan(WebDavDiscoveryUtil.ipNumber(ia.getAddress().getHostAddress())))
                        interfaces.add(new Link(ni,ia.getAddress(),prefix,requested));
                }
            }
        } catch(SocketException e) {return Collections.emptyList();}
        ExecutorService pool=Executors.newFixedThreadPool(Math.max(1,Math.min(8,interfaces.size())),WebDavDiscoveryUtil.threads("dav-mdns"));
        List<Future<List<WebDavDiscoveryUtil.Endpoint>>> jobs=new ArrayList<>();
        long end=System.nanoTime()+TimeUnit.MILLISECONDS.toNanos(ms+150);
        try {
            for(Link link:interfaces)jobs.add(pool.submit(()->discoverOn(link,ms)));
            List<WebDavDiscoveryUtil.Endpoint> out=new ArrayList<>();
            for(Future<List<WebDavDiscoveryUtil.Endpoint>> f:jobs) try {out.addAll(f.get(Math.max(1,TimeUnit.NANOSECONDS.toMillis(end-System.nanoTime())),TimeUnit.MILLISECONDS));}catch(Exception ignored){}
            return out;
        } finally {pool.shutdownNow();}
    }
    static List<WebDavDiscoveryUtil.Endpoint> discoverOn(Link link,int ms) {
        Cache cache=new Cache();
        try(MulticastSocket socket=openSocket(link)) {
            NetworkInterface ni=link.ni;
            socket.setNetworkInterface(ni);socket.setTimeToLive(255);socket.setSoTimeout(100);
            InetAddress group=InetAddress.getByAddress(new byte[]{(byte)224,0,0,(byte)251});
            send(socket,group,HTTP,12,socket.getLocalPort()==5353);send(socket,group,HTTPS,12,socket.getLocalPort()==5353);
            long end=System.nanoTime()+TimeUnit.MILLISECONDS.toNanos(ms), retry=end-TimeUnit.MILLISECONDS.toNanos(ms/2);
            boolean retried=false;byte[] bytes=new byte[9000];
            while(System.nanoTime()<end&&!Thread.currentThread().isInterrupted()) {
                if(!retried&&System.nanoTime()>=retry){send(socket,group,HTTP,12);send(socket,group,HTTPS,12);retried=true;}
                DatagramPacket packet=new DatagramPacket(bytes,bytes.length);
                try {socket.receive(packet);}catch(SocketTimeoutException e){continue;}
                if(packet.getPort()!=5353 || !link.contains(packet.getAddress().getHostAddress()))continue;
                try {cache.accept(Arrays.copyOf(bytes,packet.getLength()));}catch(IOException e){continue;}
                for(Map.Entry<String,Service> entry:cache.services.entrySet()) {
                    Service s=entry.getValue();
                    if(s.type==null)continue;
                    if(s.target==null) {
                        if(cache.asked.size()<64&&cache.asked.add(entry.getKey())){send(socket,group,entry.getKey(),33);send(socket,group,entry.getKey(),16);}
                    } else if(!cache.addresses.containsKey(s.target)&&cache.asked.size()<64&&cache.asked.add(s.target)) send(socket,group,s.target,1);
                }
            }
        } catch(IOException|RuntimeException ignored) { /* Multicast failure does not suppress TCP fallback. */ }
        return cache.endpoints(link);
    }
    static MulticastSocket openSocket(Link link) throws IOException {
        MulticastSocket socket=new MulticastSocket(null);
        try {
            socket.setReuseAddress(true);
            bindDevice(socket,link.ni);
            socket.bind(new InetSocketAddress(5353));
            socket.joinGroup(new InetSocketAddress("224.0.0.251",5353),link.ni);
            return socket;
        } catch(IOException unavailable) {
            socket.close();
            MulticastSocket fallback=new MulticastSocket(null);
            try {
                bindDevice(fallback,link.ni);
                fallback.bind(new InetSocketAddress(link.local,0));
                System.err.println("mDNS "+link.ni.getName()+": using legacy unicast replies ("+unavailable+")");
                return fallback;
            }catch(IOException e){fallback.close();throw e;}
        }
    }
    private static final java.util.concurrent.atomic.AtomicBoolean desktopReported=new java.util.concurrent.atomic.AtomicBoolean();
    static void bindDevice(Object socket,NetworkInterface ni) throws IOException {
        // Root app_process can pin ingress and egress, including overlapping subnets.
        Class<?> os;
        try {os=Class.forName("android.system.Os");}catch(ClassNotFoundException desktop){
            if("Android Runtime".equals(System.getProperty("java.runtime.name")))throw new IOException("Android socket binding unavailable",desktop);
            if(desktopReported.compareAndSet(false,true))System.err.println("mDNS: host routing without Android device binding");
            return;
        }
        try {
            Class<?> type=socket instanceof Socket?Socket.class:DatagramSocket.class;
            Object fd=type.getMethod("getFileDescriptor$").invoke(socket);
            os.getMethod("setsockoptIfreq",FileDescriptor.class,int.class,int.class,String.class)
                .invoke(null,fd,1,25,ni.getName()); // SOL_SOCKET / SO_BINDTODEVICE on Linux
        }catch(ReflectiveOperationException e){throw new IOException("Cannot bind discovery socket to "+ni.getName(),e);}
    }
    static void send(DatagramSocket socket,InetAddress group,String name,int type) throws IOException {
        send(socket,group,name,type,false);
    }
    static void send(DatagramSocket socket,InetAddress group,String name,int type,boolean unicast) throws IOException {
        byte[] query=query(name,type);if(unicast)query[query.length-2]=(byte)0x80;socket.send(new DatagramPacket(query,query.length,group,5353));
    }
    static byte[] query(String name,int type) throws IOException {
        ByteArrayOutputStream b=new ByteArrayOutputStream();DataOutputStream d=new DataOutputStream(b);
        d.writeShort(0);d.writeShort(0);d.writeShort(1);d.writeShort(0);d.writeShort(0);d.writeShort(0);
        for(String label:name.split("\\.")) {byte[] v=label.getBytes(StandardCharsets.UTF_8);if(v.length<1||v.length>63)throw new IOException("DNS label");d.writeByte(v.length);d.write(v);}
        d.writeByte(0);d.writeShort(type);d.writeShort(1);return b.toByteArray();
    }
    static final class Reader {
        final byte[] bytes;int pos;
        Reader(byte[] b){bytes=b;}
        int u8() throws IOException {if(pos>=bytes.length)throw new EOFException();return bytes[pos++]&255;}
        int u16() throws IOException {return (u8()<<8)|u8();}
        long u32() throws IOException {return ((long)u16()<<16)|u16();}
        String name() throws IOException {
            int at=pos, resume=-1, hops=0;StringBuilder s=new StringBuilder();
            while(true) {
                if(at>=bytes.length||++hops>64)throw new IOException("DNS name cycle");int n=bytes[at++]&255;
                if((n&192)==192) {if(at>=bytes.length)throw new EOFException();int target=((n&63)<<8)|(bytes[at++]&255);if(resume<0)resume=at;at=target;continue;}
                if(n==0)break;
                if(n>63||at+n>bytes.length||s.length()+n+1>255)throw new IOException("DNS name size");
                s.append(new String(bytes,at,n,StandardCharsets.UTF_8)).append('.');at+=n;
            }
            pos=resume<0?at:resume;return s.toString();
        }
    }
}
