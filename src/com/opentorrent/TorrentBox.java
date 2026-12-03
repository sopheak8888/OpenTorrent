package com.opentorrent;

import android.content.Context;
import android.os.Environment;
import android.util.Log;

import org.libtorrent4j.AlertListener;
import org.libtorrent4j.FileStorage;
import org.libtorrent4j.SessionHandle;
import org.libtorrent4j.SessionManager;
import org.libtorrent4j.SessionParams;
import org.libtorrent4j.SettingsPack;
import org.libtorrent4j.Sha1Hash;
import org.libtorrent4j.TorrentFlags;
import org.libtorrent4j.TorrentHandle;
import org.libtorrent4j.TorrentInfo;
import org.libtorrent4j.TorrentStatus;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;

/**
 * The whole torrent engine lives here: one session, one process, no alarms,
 * no boot receivers, no ad SDKs, no resurrection loop.
 *
 * Battery contract:
 *  - the libtorrent session only exists while the foreground service runs;
 *  - the service only runs while something is actually transferring.
 */
public class TorrentBox {

    private static final String TAG = "OpenTorrent";
    private static final String TASKS_KEY = "tasks_json";
    private static final String ALREADY_ADDED = "This torrent is already in the list";

    public interface Listener {
        void onChanged();
    }

    public interface AddCallback {
        void onResult(String error); // null error == success
    }

    private static TorrentBox instance;

    private final Context ctx;
    private final Prefs prefs;
    private final LinkedHashMap<String, Task> tasks = new LinkedHashMap<>();
    private final List<Listener> listeners = new ArrayList<>();

    private SessionManager sm;
    private String lastError;

    private TorrentBox(Context c) {
        ctx = c.getApplicationContext();
        prefs = new Prefs(ctx);
        load();
    }

    public static synchronized TorrentBox get(Context c) {
        if (instance == null) instance = new TorrentBox(c);
        return instance;
    }

    // ---------------------------------------------------------------- listeners

    public void addListener(Listener l) {
        if (!listeners.contains(l)) listeners.add(l);
    }

    public void removeListener(Listener l) {
        listeners.remove(l);
    }

    private void notifyChanged() {
        for (Listener l : new ArrayList<>(listeners)) {
            try {
                l.onChanged();
            } catch (Throwable t) {
                Log.w(TAG, "listener", t);
            }
        }
    }

    public String lastError() { return lastError; }
    public void clearError() { lastError = null; }

    // ------------------------------------------------------------------ session

    public synchronized boolean isRunning() {
        return sm != null && sm.isRunning();
    }

    public synchronized void startSession() {
        if (sm != null) {
            if (sm.isRunning()) return;
            sm.start(sessionParams());
            return;
        }
        sm = new SessionManager();
        sm.start(sessionParams());

        try {
            SettingsPack sp = new SettingsPack();
            sp.setEnableDht(true);
            sp.setEnableLsd(true);
            sm.applySettings(sp);
        } catch (Throwable e) {
            Log.w(TAG, "settings", e);
        }

        int dl = prefs.maxDownloadKb();
        int ul = prefs.maxUploadKb();
        if (dl > 0) sm.downloadRateLimit(dl * 1024);
        if (ul > 0) sm.uploadRateLimit(ul * 1024);
        sm.listenInterfaces("0.0.0.0:" + prefs.listenPort());

        sm.addListener(alertListener);

        for (Task t : new ArrayList<>(tasks.values())) {
            if (t.paused) continue;
            reattach(t);
        }
        Log.i(TAG, "session started, " + tasks.size() + " task(s)");
        notifyChanged();
    }

    /**
     * Use the POSIX disk back end, not the default mmap back end. The mmap back end
     * first sets each file to its full size. On an exFAT or FAT32 SD card, the system
     * then writes zeros in all of that space. For a 100 GB torrent, the disk threads
     * stay blocked for an hour, and the process cannot stop. The POSIX back end
     * makes a file larger only when data comes in.
     */
    private static SessionParams sessionParams() {
        SessionParams p = new SessionParams();
        p.setPosixDiskIO();
        return p;
    }

    /**
     * Adds the torrent to the session. On a removable volume, the torrent downloads
     * its pieces in order. Each write is then near the end of the file, so the system
     * writes zeros only in a small gap (see SaveFolder.onRemovableVolume).
     */
    private void addToSession(TorrentInfo ti, File saveDir) {
        if (SaveFolder.onRemovableVolume(saveDir.getAbsolutePath())) {
            sm.download(ti, saveDir, null, null, null, TorrentFlags.SEQUENTIAL_DOWNLOAD);
        } else {
            sm.download(ti, saveDir);
        }
    }

    public synchronized void stopSession() {
        if (sm != null) {
            try {
                sm.stop();
            } catch (Throwable t) {
                Log.w(TAG, "stop", t);
            }
            sm = null;
        }
        for (Task t : tasks.values()) {
            t.dlRate = 0;
            t.ulRate = 0;
        }
        notifyChanged();
    }

    public synchronized SessionManager session() { return sm; }

    private final AlertListener alertListener = new AlertListener() {
        @Override
        public int[] types() {
            return null; // all
        }

        @Override
        public void alert(org.libtorrent4j.alerts.Alert<?> a) {
            try {
                String w = a.what();
                if (w == null) return;
                boolean interesting = w.contains("error") || w.contains("tracker")
                        || "add_torrent".equals(w) || "state_changed".equals(w)
                        || "torrent_removed".equals(w) || w.startsWith("torrent_delete");
                if (!interesting) return;
                Log.i(TAG, "alert " + w + ": " + trim(a.message()));
            } catch (Throwable ignored) {
            }
        }
    };

    private static String trim(String s) {
        if (s == null) return "";
        s = s.replace('\n', ' ');
        return s.length() > 300 ? s.substring(0, 300) : s;
    }

    private void reattach(Task t) {
        try {
            if (t.torrentPath != null) {
                File f = new File(t.torrentPath);
                if (f.exists()) {
                    TorrentInfo ti = new TorrentInfo(f);
                    String n = ti.name();
                    if (n != null && n.length() > 0) t.name = n;
                    addToSession(ti, new File(t.saveDir));
                    return;
                }
            }
            if (t.magnet != null) {
                addToSession(new TorrentInfo(fetchMagnetBytes(t.magnet)), new File(t.saveDir));
            }
        } catch (Throwable e) {
            Log.w(TAG, "reattach failed " + t.name + ": " + e.getMessage());
        }
    }

    private byte[] fetchMagnetBytes(String uri) {
        return sm.fetchMagnet(uri, 60, new File(ctx.getFilesDir(), "resume"));
    }

    // -------------------------------------------------------------------- tasks

    public synchronized List<Task> tasks() {
        return new ArrayList<>(tasks.values());
    }

    public synchronized Task task(String id) {
        return tasks.get(id);
    }

    /** True when something is actually moving — drives wake lock and service life. */
    public synchronized boolean hasActive() {
        for (Task t : tasks.values()) {
            if (isActive(t)) return true;
        }
        return false;
    }

    public boolean isActive(Task t) {
        if (t.paused) return false;
        if (t.complete && !prefs.seedAfterDone()) return false;
        TorrentStatus.State s = stateOf(t);
        if (s == null) return false;
        switch (s) {
            case DOWNLOADING:
            case DOWNLOADING_METADATA:
            case CHECKING_FILES:
            case CHECKING_RESUME_DATA:
                return true;
            case SEEDING:
                return prefs.seedAfterDone();
            default:
                return false;
        }
    }

    public synchronized long totalDownloadRate() {
        long r = 0;
        for (Task t : tasks.values()) if (!t.paused) r += t.dlRate;
        return r;
    }

    public synchronized long totalUploadRate() {
        long r = 0;
        for (Task t : tasks.values()) if (!t.paused) r += t.ulRate;
        return r;
    }

    public synchronized int activeCount() {
        int n = 0;
        for (Task t : tasks.values()) if (isActive(t)) n++;
        return n;
    }

    public synchronized float overallProgress() {
        float p = 0;
        int n = 0;
        for (Task t : tasks.values()) {
            p += Math.min(1f, t.progress);
            n++;
        }
        return n == 0 ? 0 : p / n;
    }

    // --------------------------------------------------------------------- add

    public static File defaultSaveDir(Context c) {
        File f = new File(Environment.getExternalStorageDirectory(), "Download/OpenTorrent");
        if (SaveFolder.canWrite(f)) return f;
        File ext = c.getExternalFilesDir(null);
        if (ext == null) ext = c.getFilesDir();
        File fallback = new File(ext, "downloads");
        fallback.mkdirs();
        return fallback;
    }

    /**
     * The folder for new torrents: the folder that the user chose, else the default.
     * If the app cannot write to the chosen folder (for example, the user removed
     * the SD card), this method throws. It does not silently use a different folder.
     */
    public File saveDir() throws IOException {
        String chosen = prefs.saveDir();
        if (chosen == null) return defaultSaveDir(ctx);
        File dir = new File(chosen);
        if (!SaveFolder.canWrite(dir)) {
            throw new IOException("Cannot write to " + chosen + ". Choose a different save folder.");
        }
        return dir;
    }

    /** The folder for new torrents, for display. */
    public String saveDirPath() {
        String chosen = prefs.saveDir();
        return chosen != null ? chosen : defaultSaveDir(ctx).getAbsolutePath();
    }

    /** Adds a .torrent payload (already decoded bytes). Safe from any thread. */
    public synchronized Task addTorrentFile(byte[] data, String displayName) throws Exception {
        TorrentInfo ti = new TorrentInfo(data);
        String hex = ti.infoHash().toHex().toLowerCase();
        // A second Task with the same hash would replace the first one and lose its folder and state.
        if (tasks.containsKey(hex)) throw new IllegalStateException(ALREADY_ADDED);
        File saveDir = saveDir();
        startSession();

        File dir = new File(ctx.getFilesDir(), "torrents");
        dir.mkdirs();
        File tf = new File(dir, hex + ".torrent");
        writeFile(tf, data);

        Task t = new Task();
        t.id = hex;
        String realName = ti.name();
        t.name = (realName != null && realName.length() > 0) ? realName
                : (displayName != null ? displayName : hex);
        t.saveDir = saveDir.getAbsolutePath();
        t.addedAt = System.currentTimeMillis();
        t.torrentPath = tf.getAbsolutePath();
        t.totalBytes = ti.totalSize();

        addToSession(ti, saveDir);
        tasks.put(hex, t);
        persist();
        notifyChanged();
        return t;
    }

    /**
     * Magnet links need metadata first; that is the only blocking step and it runs
     * off the UI thread. The resolved .torrent is cached, so a restart never needs
     * the network again.
     */
    public void addMagnetAsync(String uri, AddCallback cb) {
        new Thread(() -> {
            String error = null;
            try {
                String hex = hashFromMagnet(uri);
                if (hex == null) {
                    throw new IllegalArgumentException("Only 40-char hex info hashes are supported");
                }
                if (task(hex) != null) throw new IllegalStateException(ALREADY_ADDED);
                saveDir(); // stop before the metadata wait if the save folder is not writable
                startSession();
                byte[] data = fetchMagnetBytes(uri);
                if (data == null || data.length == 0) {
                    throw new IllegalStateException("No peers found for this magnet (metadata timeout)");
                }
                Task t = addTorrentFile(data, null);
                t.magnet = uri;
                persist();
            } catch (Throwable t) {
                error = t.getMessage();
                Log.w(TAG, "add magnet failed", t);
            }
            if (cb != null) cb.onResult(error);
            notifyChanged();
        }, "magnet-resolve").start();
    }

    private static void writeFile(File f, byte[] data) throws Exception {
        FileOutputStream out = new FileOutputStream(f);
        try {
            out.write(data);
        } finally {
            out.close();
        }
    }

    public static String hashFromMagnet(String uri) {
        if (uri == null) return null;
        String marker = "urn:btih:";
        int i = uri.toLowerCase().indexOf(marker);
        if (i < 0) return null;
        int start = i + marker.length();
        int end = start;
        while (end < uri.length() && isHex(uri.charAt(end))) end++;
        if (end - start != 40) return null;
        return uri.substring(start, end).toLowerCase();
    }

    private static boolean isHex(char c) {
        return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
    }

    // ----------------------------------------------------------------- actions

    public synchronized void pause(String id) {
        Task t = tasks.get(id);
        if (t == null) return;
        t.paused = true;
        TorrentHandle h = handle(t);
        if (h != null) {
            try {
                h.pause();
            } catch (Throwable ignored) {
            }
        }
        persist();
        notifyChanged();
    }

    public synchronized void resume(String id) {
        Task t = tasks.get(id);
        if (t == null) return;
        t.paused = false;
        TorrentHandle h = handle(t);
        if (h != null) {
            try {
                h.resume();
            } catch (Throwable ignored) {
            }
        } else if (isRunning()) {
            reattach(t);
        }
        persist();
        notifyChanged();
    }

    public synchronized void pauseAll() {
        for (Task t : new ArrayList<>(tasks.values())) {
            if (!t.paused) pause(t.id);
        }
    }

    public synchronized void resumeAll() {
        for (Task t : new ArrayList<>(tasks.values())) {
            if (t.paused) resume(t.id);
        }
    }

    /** Works in all states: downloading, paused, complete, and with the engine stopped. */
    public synchronized void remove(String id, boolean deleteFiles) {
        Task t = tasks.get(id);
        if (t == null) return;
        // Read the file list before this method deletes the .torrent file.
        List<File> payload = deleteFiles ? payloadFiles(t) : Collections.<File>emptyList();
        TorrentHandle h = handle(t);
        if (h != null && h.isValid()) {
            try {
                // With DELETE_FILES, libtorrent deletes the files after its disk writes stop.
                if (deleteFiles) sm.remove(h, SessionHandle.DELETE_FILES);
                else sm.remove(h);
            } catch (Throwable e) {
                Log.w(TAG, "remove failed " + t.name + ": " + e.getMessage());
            }
        }
        if (t.torrentPath != null) new File(t.torrentPath).delete();
        if (deleteFiles && t.saveDir != null) {
            // Also delete here: a paused torrent or a stopped engine has no handle.
            // A large torrent can have many files, so do not block the UI thread.
            final String saveDir = t.saveDir;
            final String hash = t.id;
            final List<File> files = payload;
            new Thread(() -> deletePayload(saveDir, hash, files), "delete-files").start();
        }
        tasks.remove(id);
        persist();
        notifyChanged();
    }

    /** The torrent's files in its save folder, from its saved .torrent file. */
    private static List<File> payloadFiles(Task t) {
        List<File> out = new ArrayList<>();
        if (t.saveDir == null || t.torrentPath == null) return out;
        File tf = new File(t.torrentPath);
        if (!tf.isFile()) return out;
        try {
            FileStorage fs = new TorrentInfo(tf).files();
            for (int i = 0; i < fs.numFiles(); i++) {
                if (!fs.padFileAt(i)) out.add(new File(t.saveDir, fs.filePath(i)));
            }
        } catch (Throwable e) {
            Log.w(TAG, "file list failed " + t.name + ": " + e.getMessage());
        }
        if (out.isEmpty()) Log.w(TAG, "no file list for " + t.name + ": cannot delete its files");
        return out;
    }

    /**
     * Deletes only the files of the torrent, then its folders if they are empty.
     * This method never deletes other files in the save folder.
     */
    private static void deletePayload(String saveDir, String hash, List<File> files) {
        String root = canonical(new File(saveDir));
        if (root == null) return;
        String prefix = root + File.separator;
        // Reverse order puts a subfolder before its parent folder.
        TreeSet<String> dirs = new TreeSet<>(Collections.<String>reverseOrder());
        int deleted = 0;
        for (File f : files) {
            String path = canonical(f);
            if (path == null || !path.startsWith(prefix)) continue;
            if (new File(path).delete()) deleted++;
            for (File d = new File(path).getParentFile(); d != null; d = d.getParentFile()) {
                String dp = d.getAbsolutePath();
                if (!dp.startsWith(prefix)) break;
                dirs.add(dp);
            }
        }
        for (String d : dirs) new File(d).delete(); // a folder that is not empty stays
        new File(root, "." + hash + ".parts").delete();
        Log.i(TAG, "deleted " + deleted + " of " + files.size() + " file(s) in " + root);
    }

    private static String canonical(File f) {
        try {
            return f.getCanonicalPath();
        } catch (IOException e) {
            return null;
        }
    }

    // ------------------------------------------------------------------ refresh

    private TorrentHandle handle(Task t) {
        if (sm == null || t.id == null) return null;
        try {
            return sm.find(Sha1Hash.parseHex(t.id));
        } catch (Throwable e) {
            return null;
        }
    }

    private TorrentStatus.State stateOf(Task t) {
        TorrentHandle h = handle(t);
        if (h == null) return null;
        try {
            return h.status().state();
        } catch (Throwable e) {
            return null;
        }
    }

    /** Called by the service every tick. Cheap; creates no wake-ups by itself. */
    public synchronized void refresh() {
        if (sm == null) return;
        for (Task t : tasks.values()) {
            TorrentHandle h = handle(t);
            if (h == null) {
                if (!t.paused) t.state = "queued";
                continue;
            }
            try {
                TorrentStatus s = h.status();
                t.state = stateName(s.state());
                t.progress = s.progress();
                t.totalBytes = s.totalWanted();
                t.doneBytes = s.totalWantedDone();
                t.dlRate = t.paused ? 0 : s.downloadRate();
                t.ulRate = t.paused ? 0 : s.uploadRate();
                t.peers = s.numPeers();
                long wanted = s.totalWanted();
                boolean done = s.isFinished()
                        || s.state() == TorrentStatus.State.SEEDING
                        || (wanted > 0 && s.totalWantedDone() >= wanted);
                if (done && !t.complete) {
                    t.complete = true;
                    t.doneBytes = t.totalBytes;
                    persist(); // remember it, so a relaunch does not re-check or auto-start
                }
                String n = s.name();
                if (n != null && n.length() > 0 && !n.equals("0")) t.name = n;
            } catch (Throwable ignored) {
            }
        }
        notifyChanged();
    }

    private static String stateName(TorrentStatus.State s) {
        switch (s) {
            case DOWNLOADING: return "downloading";
            case DOWNLOADING_METADATA: return "downloading_metadata";
            case CHECKING_FILES:
            case CHECKING_RESUME_DATA: return "checking";
            case FINISHED: return "finished";
            case SEEDING: return "seeding";
            default: return "queued";
        }
    }

    public synchronized void applyLimits() {
        if (sm == null) return;
        int dl = prefs.maxDownloadKb();
        int ul = prefs.maxUploadKb();
        sm.downloadRateLimit(dl > 0 ? dl * 1024 : 0);
        sm.uploadRateLimit(ul > 0 ? ul * 1024 : 0);
    }

    // -------------------------------------------------------------- persistence

    private void persist() {
        try {
            String json = tasksJson();
            Log.i(TAG, "persist: " + tasks.size() + " task(s), " + json.length() + " chars");
            prefs.raw().edit().putString(TASKS_KEY, json).apply();
        } catch (Throwable t) {
            Log.w(TAG, "persist", t);
        }
    }

    /** Blocking write, used right before the process is torn down on Exit. */
    public synchronized void persistNow() {
        try {
            prefs.raw().edit().putString(TASKS_KEY, tasksJson()).commit();
        } catch (Throwable t) {
            Log.w(TAG, "persistNow", t);
        }
    }

    private String tasksJson() throws Exception {
        JSONArray arr = new JSONArray();
        for (Task t : tasks.values()) arr.put(t.toJson());
        return arr.toString();
    }

    /** Used by Exit: drop all live state so nothing can keep running. */
    public synchronized void shutdownEngine() {
        stopSession();
    }

    private void load() {
        String raw = prefs.raw().getString(TASKS_KEY, null);
        Log.i(TAG, "load: " + (raw == null ? "no saved tasks" : raw.length() + " chars"));
        if (raw == null) return;
        try {
            JSONArray arr = new JSONArray(raw);
            for (int i = 0; i < arr.length(); i++) {
                Task t = Task.fromJson(arr.getJSONObject(i));
                if (t.id != null) tasks.put(t.id, t);
            }
        } catch (Throwable t) {
            Log.w(TAG, "load", t);
        }
    }

    /** Engine health for logs/diagnostics. */
    public synchronized String diag() {
        if (sm == null) return "engine=off";
        int peers = 0;
        for (Task t : tasks.values()) peers += t.peers;
        long dht = -1;
        try {
            dht = sm.dhtNodes();
        } catch (Throwable ignored) {
        }
        String eps = "";
        try {
            eps = String.valueOf(sm.listenEndpoints());
        } catch (Throwable ignored) {
        }
        return "engine=on dht=" + dht + " torrents=" + tasks.size() + " peers=" + peers + " eps=" + eps;
    }

    public String summary() {
        int n = tasks.size();
        if (n == 0) return "No torrents";
        return n + (n == 1 ? " torrent" : " torrents") + " · " + activeCount() + " active";
    }

    public Collection<Task> snapshot() {
        return new ArrayList<>(tasks.values());
    }

    public Map<String, Task> map() {
        return new LinkedHashMap<>(tasks);
    }
}