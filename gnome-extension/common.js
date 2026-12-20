// SPDX-License-Identifier: GPL-2.0-or-later
//
// Finding the Bing Dynamic Desktop app and its data folder. Shared by extension.js and
// prefs.js, so only GLib/Gio here (no Shell imports), and nothing runs at import time.
//
// The app is portable: it keeps everything in a `data` folder next to its program, or in
// ~/.local/share/BingDynamicDesktop when that folder can't be written. When it first runs it
// adds ~/.local/share/applications/bing-dynamic-desktop.desktop, whose Exec line is the
// program's path, so that's where we look for it. Both can be overridden in the settings.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

export const APP_FOLDER = 'BingDynamicDesktop';
export const DESKTOP_ID = 'bing-dynamic-desktop.desktop';

/** The extension's own settings file (a small JSON file, so no GSettings schema is needed). */
export function configFile() {
    return Gio.File.new_for_path(
        GLib.build_filenamev([GLib.get_user_config_dir(), 'bing-dynamic-desktop-extension.json']));
}

/** {appPath, dataDir} from the settings file's text; empty strings mean "find it". */
export function parseConfig(text) {
    const cfg = {appPath: '', dataDir: ''};
    if (!text)
        return cfg;
    try {
        const obj = JSON.parse(text);
        if (obj && typeof obj.appPath === 'string')
            cfg.appPath = obj.appPath.trim();
        if (obj && typeof obj.dataDir === 'string')
            cfg.dataDir = obj.dataDir.trim();
    } catch {
        // A broken file counts as no settings.
    }
    return cfg;
}

/** Where the app's .desktop files live: the app-menu entry first, then "start at login". */
export function desktopEntryFiles() {
    return [
        GLib.build_filenamev([GLib.get_user_data_dir(), 'applications', DESKTOP_ID]),
        GLib.build_filenamev([GLib.get_user_config_dir(), 'autostart', DESKTOP_ID]),
    ].map(p => Gio.File.new_for_path(p));
}

/** The program path from a .desktop file's text (its Exec line's first word), or null. */
export function exeFromDesktopEntry(text) {
    if (!text)
        return null;
    try {
        const kf = new GLib.KeyFile();
        kf.load_from_bytes(new GLib.Bytes(new TextEncoder().encode(text)), GLib.KeyFileFlags.NONE);
        // get_string undoes the file's own escaping; shell_parse_argv the Exec quoting.
        const exec = kf.get_string('Desktop Entry', 'Exec');
        const [ok, argv] = GLib.shell_parse_argv(exec);
        if (!ok || argv.length === 0)
            return null;
        const exe = argv[0].replace(/%%/g, '%');
        return GLib.path_is_absolute(exe) ? exe : null;
    } catch {
        return null;
    }
}

/** The data folder the app falls back to when the one next to the program isn't writable. */
export function defaultDataDir() {
    return GLib.build_filenamev([GLib.get_user_data_dir(), APP_FOLDER]);
}

/** The file's text, or null if it can't be read. */
export function readText(file, cancellable = null) {
    return new Promise(resolve => {
        file.load_contents_async(cancellable, (f, res) => {
            try {
                const [, bytes] = f.load_contents_finish(res);
                resolve(new TextDecoder().decode(bytes));
            } catch {
                resolve(null);
            }
        });
    });
}

/** The file's Gio.FileInfo with the given attributes, or null if it doesn't exist. */
export function queryInfo(file, attributes, cancellable = null) {
    return new Promise(resolve => {
        file.query_info_async(attributes, Gio.FileQueryInfoFlags.NONE, GLib.PRIORITY_DEFAULT,
            cancellable, (f, res) => {
                try {
                    resolve(f.query_info_finish(res));
                } catch {
                    resolve(null);
                }
            });
    });
}

export async function exists(path, cancellable = null) {
    return (await queryInfo(Gio.File.new_for_path(path), 'standard::type', cancellable)) !== null;
}

/**
 * Where the app and its data are: {exe, dataDir}. exe is null when it can't be found (the app
 * hasn't been run yet and no path is set); dataDir is always a best guess.
 */
export async function findApp(cfg, cancellable = null) {
    let exe = cfg.appPath || null;
    if (!exe) {
        for (const file of desktopEntryFiles()) {
            // eslint-disable-next-line no-await-in-loop
            const candidate = exeFromDesktopEntry(await readText(file, cancellable));
            // eslint-disable-next-line no-await-in-loop
            if (candidate && await exists(candidate, cancellable)) {
                exe = candidate;
                break;
            }
        }
    }
    let dataDir = cfg.dataDir || null;
    if (!dataDir && exe) {
        const portable = GLib.build_filenamev([GLib.path_get_dirname(exe), 'data']);
        for (const name of ['status.json', 'config.json']) {
            // eslint-disable-next-line no-await-in-loop
            if (await exists(GLib.build_filenamev([portable, name]), cancellable)) {
                dataDir = portable;
                break;
            }
        }
    }
    return {exe, dataDir: dataDir || defaultDataDir()};
}
