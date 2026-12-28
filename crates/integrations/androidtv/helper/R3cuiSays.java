import java.io.ByteArrayOutputStream;
import java.io.OutputStream;
import java.lang.reflect.Field;
import java.util.Arrays;
import java.util.List;
import java.util.Set;

/**
 * Prints all that the media sessions of an Android TV box say of what they play. `dumpsys media_session` has no more than three
 * lines of it, which leave out how long it is, its picture, and whose a song is when its app gives lines of its own to be shown.
 * It reads that and nothing else, changes nothing, sends nothing, and ends. The box's shell runs it, over ADB:
 *
 *   CLASSPATH=<this>.dex app_process /system/bin R3cuiSays [package]
 *
 * First comes how many sessions there are, `sessions=2`. Then `package=` begins each, with a line for each thing it says,
 * `name=value`, and `art=` for its picture, if it names no place on the net for one.
 *
 * Android's classes are reached by their names, so nothing of Android is needed to build it. `says.dex` is made of this by a
 * JDK and R8 (https://maven.google.com/web/index.html#com.android.tools:r8):
 *
 *   javac --release 8 -d out R3cuiSays.java
 *   java -cp r8.jar com.android.tools.r8.D8 --release --min-api 23 --output out out/R3cuiSays.class
 *   mv out/classes.dex says.dex
 *
 * R8 warns that it does not know `Thread`, as it is not given Android's classes. That does not matter here.
 */
public final class R3cuiSays extends Thread {
    /** Where a picture may be, an album's before any other. */
    private static final List<String> ART = Arrays.asList("android.media.metadata.ALBUM_ART", "android.media.metadata.ART", "android.media.metadata.DISPLAY_ICON");
    /** Smaller ones are icons, and nothing to fill a screen with. */
    private static final int SMALLEST = 160;
    /** Should Android never answer, it ends all the same, after so many milliseconds. */
    private static final long AT_MOST = 30000;

    public static void main(String[] args) {
        Thread end = new R3cuiSays();
        end.setDaemon(true);
        end.start();
        try {
            say(args.length > 0 ? args[0] : null);
        } catch (Throwable e) {
            Throwable why = e.getCause() != null ? e.getCause() : e;
            System.out.println("failed=" + line(why));
        }
        System.out.flush();
        // Android's own threads would keep it running.
        Runtime.getRuntime().halt(0);
    }

    @Override
    public void run() {
        try {
            sleep(AT_MOST);
            Runtime.getRuntime().halt(1);
        } catch (InterruptedException e) {
            // Nobody does that here.
        }
    }

    private static void say(String only) throws Exception {
        Class<?> loopers = Class.forName("android.os.Looper"), threads = Class.forName("android.app.ActivityThread");
        Class<?> contexts = Class.forName("android.content.Context"), managers = Class.forName("android.media.session.MediaSessionManager");
        Class<?> sessions = Class.forName("android.media.session.MediaController");
        loopers.getMethod("prepareMainLooper").invoke(null);
        Object context = threads.getMethod("getSystemContext").invoke(threads.getMethod("systemMain").invoke(null));
        Object manager = contexts.getMethod("getSystemService", String.class).invoke(context, "media_session");
        List<?> all = (List<?>) managers.getMethod("getActiveSessions", Class.forName("android.content.ComponentName")).invoke(manager, new Object[] {null});
        System.out.println("sessions=" + all.size());
        for (Object session : all) {
            Object of = sessions.getMethod("getPackageName").invoke(session);
            if (only != null && !only.equals(of)) {
                continue;
            }
            System.out.println("package=" + line(of));
            Object metadata = sessions.getMethod("getMetadata").invoke(session);
            if (metadata != null) {
                say(metadata);
            }
        }
    }

    private static void say(Object metadata) throws Exception {
        Class<?> metadatas = Class.forName("android.media.MediaMetadata"), bundles = Class.forName("android.os.BaseBundle");
        // Its own getters each take one kind of value, and which one a thing is of is not known.
        Field kept = metadatas.getDeclaredField("mBundle");
        kept.setAccessible(true);
        Object bundle = kept.get(metadata), art = null;
        int place = ART.size();
        boolean isOnTheNet = false;
        for (Object key : (Set<?>) metadatas.getMethod("keySet").invoke(metadata)) {
            Object value = bundles.getMethod("get", String.class).invoke(bundle, key);
            if (value == null || !value.getClass().getName().equals("android.graphics.Bitmap")) {
                System.out.println(line(key) + "=" + line(value));
                String name = String.valueOf(key);
                isOnTheNet |= name.endsWith("_URI") && ART.contains(name.substring(0, name.length() - 4)) && String.valueOf(value).startsWith("https://");
            } else if (ART.indexOf(key) >= 0 && ART.indexOf(key) < place && isBig(value)) {
                art = value;
                place = ART.indexOf(key);
            }
        }
        if (art != null && !isOnTheNet) {
            System.out.println("art=" + jpeg(art));
        }
    }

    private static boolean isBig(Object picture) throws Exception {
        Class<?> bitmaps = Class.forName("android.graphics.Bitmap");
        return (Integer) bitmaps.getMethod("getWidth").invoke(picture) >= SMALLEST && (Integer) bitmaps.getMethod("getHeight").invoke(picture) >= SMALLEST;
    }

    private static String jpeg(Object picture) throws Exception {
        Class<?> bitmaps = Class.forName("android.graphics.Bitmap"), formats = Class.forName("android.graphics.Bitmap$CompressFormat");
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        bitmaps.getMethod("compress", formats, int.class, OutputStream.class).invoke(picture, formats.getField("JPEG").get(null), 88, out);
        // 2 is NO_WRAP: all of it on one line.
        return (String) Class.forName("android.util.Base64").getMethod("encodeToString", byte[].class, int.class).invoke(null, out.toByteArray(), 2);
    }

    private static String line(Object value) {
        return String.valueOf(value).replace('\r', ' ').replace('\n', ' ');
    }
}
