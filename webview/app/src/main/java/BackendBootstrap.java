package io.github.yawasau.speedbackup.webview;

import androidx.annotation.Keep;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.zip.CRC32;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/** Root app_process fallback before the bundled tools are installed. */
@Keep
public final class BackendBootstrap {
    public static void main(String[] args) throws IOException {
        if (args.length != 1) throw new IOException("missing private staging directory");
        File output = new File(args[0], "busybox");
        try (ZipFile apk = new ZipFile(System.getenv("CLASSPATH"))) {
            ZipEntry entry = apk.getEntry("assets/backend/tools/busybox");
            if (entry == null || entry.getSize() <= 0 || !output.createNewFile())
                throw new IOException("cannot stage bundled busybox");
            CRC32 crc = new CRC32();
            try (InputStream in = apk.getInputStream(entry);
                 FileOutputStream out = new FileOutputStream(output)) {
                byte[] buf = new byte[65536];
                for (int n; (n = in.read(buf)) != -1; ) {
                    out.write(buf, 0, n);
                    crc.update(buf, 0, n);
                }
            }
            if (output.length() != entry.getSize() || crc.getValue() != entry.getCrc())
                throw new IOException("invalid bundled busybox");
        }
    }
}
