package com.opentorrent;

import android.content.Context;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import android.provider.DocumentsContract;

import java.io.File;

/**
 * Save folder helpers. The system folder picker gives a content URI, but
 * libtorrent writes with file paths. This class changes the URI to a path.
 */
final class SaveFolder {

    private static final String EXTERNAL = "com.android.externalstorage.documents";
    private static final String DOWNLOADS = "com.android.providers.downloads.documents";

    private SaveFolder() { }

    /**
     * The real folder for a tree URI from ACTION_OPEN_DOCUMENT_TREE, or null.
     * This method supports folders in the device storage and on an SD card.
     * Folders from apps or cloud storage have no path, so they give null.
     */
    static File fromTreeUri(Context c, Uri tree) {
        if (tree == null) return null;
        String docId;
        try {
            docId = DocumentsContract.getTreeDocumentId(tree);
        } catch (Throwable e) {
            return null;
        }
        if (docId == null) return null;

        String authority = tree.getAuthority();
        if (EXTERNAL.equals(authority)) {
            // "primary:Movies/Torrents" or "1A2B-3C4D:Torrents" (SD card)
            int colon = docId.indexOf(':');
            if (colon < 0) return null;
            File volume = volumeRoot(c, docId.substring(0, colon));
            if (volume == null) return null;
            String rel = docId.substring(colon + 1);
            return rel.isEmpty() ? volume : new File(volume, rel);
        }
        if (DOWNLOADS.equals(authority)) {
            // "raw:/storage/emulated/0/Download/Torrents"
            if (docId.startsWith("raw:")) return new File(docId.substring(4));
            if ("downloads".equals(docId)) {
                return Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS);
            }
        }
        return null;
    }

    private static File volumeRoot(Context c, String id) {
        if ("primary".equalsIgnoreCase(id)) return Environment.getExternalStorageDirectory();
        if ("home".equalsIgnoreCase(id)) {
            return new File(Environment.getExternalStorageDirectory(), Environment.DIRECTORY_DOCUMENTS);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            try {
                StorageManager sm = c.getSystemService(StorageManager.class);
                if (sm != null) {
                    for (StorageVolume v : sm.getStorageVolumes()) {
                        if (id.equalsIgnoreCase(v.getUuid()) && v.getDirectory() != null) {
                            return v.getDirectory();
                        }
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        File f = new File("/storage", id);
        return f.isDirectory() ? f : null;
    }

    /** A document URI that makes the picker open at this folder, or null. */
    static Uri initialUri(String path) {
        if (path == null) return null;
        String root = Environment.getExternalStorageDirectory().getAbsolutePath();
        if (!path.startsWith(root + "/")) return null;
        return DocumentsContract.buildDocumentUri(EXTERNAL,
                "primary:" + path.substring(root.length() + 1));
    }

    /**
     * True if the folder is on a removable volume, such as an SD card or a USB drive.
     * Android formats these volumes with FAT32 or exFAT. These file systems have no
     * sparse files: to make a file larger, the system first writes zeros in all of the
     * new space. Thus a write far into a large empty file can block for many minutes.
     */
    static boolean onRemovableVolume(String path) {
        if (path == null) return false;
        String p = new File(path).getAbsolutePath();
        if (!p.startsWith("/storage/")) return false;
        String volume = p.substring("/storage/".length());
        int slash = volume.indexOf('/');
        if (slash >= 0) volume = volume.substring(0, slash);
        // "emulated" and "self" are the device storage. Other names are volume IDs, such as "1A2B-3C4D".
        return !volume.isEmpty() && !"emulated".equals(volume) && !"self".equals(volume);
    }

    /** True if the folder exists (or this method can make it) and this method can write a file in it. */
    static boolean canWrite(File dir) {
        if (dir == null) return false;
        try {
            if (!dir.isDirectory() && !dir.mkdirs()) return false;
            File probe = new File(dir, ".opentorrent-probe");
            probe.delete();
            if (!probe.createNewFile()) return false;
            probe.delete();
            return true;
        } catch (Throwable e) {
            return false;
        }
    }
}
