// SPDX-License-Identifier: GPL-2.0-or-later
//
// Settings: where the app's program and data folder are, when they can't be found by
// themselves. Saved as JSON in ~/.config/bing-dynamic-desktop-extension.json, which the
// extension watches.

import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import Gtk from 'gi://Gtk';

import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';

import {configFile, findApp, parseConfig} from './common.js';

function loadConfig() {
    try {
        const [, bytes] = configFile().load_contents(null);
        return parseConfig(new TextDecoder().decode(bytes));
    } catch {
        return parseConfig(null);
    }
}

function saveConfig(cfg) {
    const file = configFile();
    const text = `${JSON.stringify(cfg, null, 2)}\n`;
    file.get_parent().make_directory_with_parents(null);
    file.replace_contents(new TextEncoder().encode(text), null, false,
        Gio.FileCreateFlags.REPLACE_DESTINATION, null);
}

export default class BingDynamicDesktopPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        const cfg = loadConfig();
        const page = new Adw.PreferencesPage({title: 'General', icon_name: 'preferences-system-symbolic'});
        window.add(page);

        const group = new Adw.PreferencesGroup({
            title: 'Bing Dynamic Desktop app',
            description: 'Leave these empty to find the app by itself (from the app-menu entry it adds the first time it runs). Press Enter or the tick to save.',
        });
        page.add(group);

        const detected = new Adw.ActionRow({title: 'Found', subtitle: 'Looking\u2026', subtitle_selectable: true});
        const showDetected = () => {
            findApp(loadConfig(), null).then(app => {
                detected.subtitle = `Program: ${app.exe ?? 'not found'}\nData: ${app.dataDir}`;
            }).catch(e => {
                detected.subtitle = e.message;
            });
        };

        const pathRow = (title, key, folder) => {
            const row = new Adw.EntryRow({title, text: cfg[key], show_apply_button: true});
            const save = () => {
                const now = loadConfig();
                now[key] = row.text.trim();
                try {
                    saveConfig(now);
                } catch (e) {
                    window.add_toast(new Adw.Toast({title: `Couldn\u2019t save: ${e.message}`}));
                }
                showDetected();
            };
            row.connect('apply', save);
            const browse = new Gtk.Button({
                icon_name: 'document-open-symbolic',
                valign: Gtk.Align.CENTER,
                tooltip_text: 'Choose\u2026',
                css_classes: ['flat'],
            });
            browse.connect('clicked', () => {
                const dialog = new Gtk.FileDialog({title});
                const done = (d, res) => {
                    try {
                        const file = folder ? d.select_folder_finish(res) : d.open_finish(res);
                        if (file?.get_path()) {
                            row.text = file.get_path();
                            save();
                        }
                    } catch {
                        // Cancelled.
                    }
                };
                if (folder)
                    dialog.select_folder(window, null, done);
                else
                    dialog.open(window, null, done);
            });
            row.add_suffix(browse);
            group.add(row);
        };
        pathRow('Program (bing-dynamic-desktop)', 'appPath', false);
        pathRow('Data folder', 'dataDir', true);
        group.add(detected);
        showDetected();

        const about = new Adw.PreferencesGroup({title: 'About'});
        page.add(about);
        const link = new Adw.ActionRow({
            title: 'Project page',
            subtitle: 'github.com/19XZE4/BingDynamicDesktop \u2014 download the app here',
            activatable: true,
        });
        link.add_suffix(new Gtk.Image({icon_name: 'go-next-symbolic'}));
        link.connect('activated', () => {
            new Gtk.UriLauncher({uri: this.metadata.url}).launch(window, null, null);
        });
        about.add(link);
    }
}
