// SPDX-License-Identifier: GPL-2.0-or-later
//
// Bing Dynamic Desktop: a top-bar menu for the app. The app is a separate program; this
// extension only reads its status.json and appends requests to its command.txt (both in the
// app's data folder), and starts the program when asked.

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Graphene from 'gi://Graphene';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {configFile, findApp, parseConfig, queryInfo, readText, exists} from './common.js';

/** Seconds between status reads: menu closed, and menu open. */
const REFRESH_CLOSED = 10;
const REFRESH_OPEN = 2;
/** The app rewrites status.json at least every 20 s while it runs. */
const RUNNING_IF_NEWER_THAN = 90;
/** How long "Check for new picture"'s answer stays in the menu (seconds). */
const CHECK_RESULT_FOR = 10 * 60;

const Indicator = GObject.registerClass(
class BddIndicator extends PanelMenu.Button {
    _init(extension) {
        super._init(0.5, 'Bing Dynamic Desktop', false);
        this._extension = extension;
        this._cancellable = new Gio.Cancellable();
        this._config = parseConfig(null);
        this._app = {exe: null, dataDir: null};
        this._status = null;
        this._running = false;
        this._refreshing = false;
        this._refreshAgain = false;
        this._timeoutId = 0;
        this._soonId = 0;
        this._progress = 0;

        const iconFile = extension.dir.get_child('icons').get_child('bing-dynamic-desktop-symbolic.svg');
        this._icon = new St.Icon({
            gicon: new Gio.FileIcon({file: iconFile}),
            style_class: 'system-status-icon',
        });
        this.add_child(this._icon);

        this._buildMenu();
        this.menu.connectObject('open-state-changed', (_menu, open) => {
            this._startTimer();
            if (open)
                this._refresh(true);
        }, this);

        this._configMonitor = configFile().monitor_file(Gio.FileMonitorFlags.NONE, null);
        this._configMonitor.connectObject('changed', () => this._loadConfig(), this);

        this._startTimer();
        this._loadConfig();
    }

    _buildMenu() {
        const info = (styleClass = null) => {
            const item = new PopupMenu.PopupMenuItem('', {reactive: false, can_focus: false});
            item.label.add_style_class_name('bdd-info');
            if (styleClass)
                item.label.add_style_class_name(styleClass);
            item.label.clutter_text.line_wrap = true;
            this.menu.addMenuItem(item);
            return item;
        };
        this._phaseItem = info('bdd-phase');
        this._titleItem = info();
        this._activityItem = info('bdd-dim');

        // A thin bar under the activity line while pictures are being made.
        this._progressItem = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false});
        // The fill spans the track and is scaled from the left, so no relayout is needed.
        this._track = new St.Widget({
            style_class: 'bdd-progress-track',
            layout_manager: new Clutter.BinLayout(),
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._fill = new St.Widget({
            style_class: 'bdd-progress-fill',
            x_expand: true,
            x_align: Clutter.ActorAlign.FILL,
            pivot_point: new Graphene.Point({x: 0, y: 0.5}),
        });
        this._track.add_child(this._fill);
        this._progressItem.add_child(this._track);
        this.menu.addMenuItem(this._progressItem);

        this._checkResultItem = info('bdd-dim');

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        const action = (label, callback) => {
            const item = new PopupMenu.PopupMenuItem(label);
            item.connectObject('activate', callback, this);
            this.menu.addMenuItem(item);
            return item;
        };
        this._startItem = action('Start the app', () => this._launch(['--background']));
        this._openItem = action('Open Bing Dynamic Desktop', () => this._launch(['--settings']));
        this._regenerateItem = action('Make today\u2019s set again', () => this._send('regenerate'));
        this._liveItem = action('Back to live time', () => this._send('live'));
        this._checkItem = action('Check for new picture', () => this._send('check'));
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        action('Extension Settings', () => this._extension.openPreferences());

        this._update();
    }

    _startTimer() {
        if (this._timeoutId)
            GLib.source_remove(this._timeoutId);
        const every = this.menu.isOpen ? REFRESH_OPEN : REFRESH_CLOSED;
        this._timeoutId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, every, () => {
            this._refresh(false);
            return GLib.SOURCE_CONTINUE;
        });
    }

    /** Read the status again shortly (after sending a command or starting the app). */
    _refreshSoon() {
        if (this._soonId)
            GLib.source_remove(this._soonId);
        this._soonId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 1500, () => {
            this._soonId = 0;
            this._refresh(true);
            return GLib.SOURCE_REMOVE;
        });
    }

    async _loadConfig() {
        const text = await readText(configFile(), this._cancellable);
        if (this._cancellable.is_cancelled())
            return;
        this._config = parseConfig(text);
        this._refresh(true);
    }

    /** Read status.json; with findAgain, also look for the app again (it may have moved). */
    async _refresh(findAgain) {
        if (this._refreshing) {
            this._refreshAgain ||= findAgain;
            return;
        }
        this._refreshing = true;
        try {
            const c = this._cancellable;
            if (findAgain || !this._app.exe || !this._app.dataDir)
                this._app = await findApp(this._config, c);
            const file = Gio.File.new_for_path(GLib.build_filenamev([this._app.dataDir, 'status.json']));
            const info = await queryInfo(file, 'time::modified', c);
            let status = null;
            let running = false;
            if (info) {
                try {
                    status = JSON.parse(await readText(file, c) ?? 'null');
                } catch {
                    status = null; // caught mid-write; keep the last one
                }
                const age = GLib.get_real_time() / 1e6 - info.get_modification_date_time().to_unix();
                running = age < RUNNING_IF_NEWER_THAN;
                const pid = status?.pid ?? this._status?.pid ?? 0;
                if (running && pid > 0)
                    running = await exists(`/proc/${pid}`, c);
            }
            if (c.is_cancelled())
                return;
            if (status || !info)
                this._status = status;
            this._running = running;
            this._update();
        } catch (e) {
            if (!this._cancellable.is_cancelled())
                console.error('Bing Dynamic Desktop:', e);
        } finally {
            this._refreshing = false;
        }
        if (this._refreshAgain && !this._cancellable.is_cancelled()) {
            this._refreshAgain = false;
            this._refresh(true);
        }
    }

    _update() {
        const s = this._status ?? {};
        const running = this._running;
        const str = v => (typeof v === 'string' ? v : '');

        let phase;
        if (!running)
            phase = this._app.exe ? 'Bing Dynamic Desktop isn\u2019t running' : 'Bing Dynamic Desktop not found';
        else if (str(s.current_phase))
            phase = str(s.next_change) ? `${s.current_phase} \u00b7 until ${s.next_change}` : s.current_phase;
        else
            phase = 'Bing Dynamic Desktop';
        this._phaseItem.label.text = phase;

        const held = running && str(s.held) !== '';
        let title = str(s.image_title);
        if (held)
            title = title ? `${title} \u00b7 picked picture shown` : 'Picked picture shown';
        this._titleItem.label.text = title;
        this._titleItem.visible = title !== '';

        let activity = '';
        let progress = null;
        if (running) {
            activity = str(s.activity);
            if (s.busy && typeof s.progress === 'number')
                progress = Math.min(Math.max(s.progress, 0), 1);
            if (s.busy && typeof s.eta_minutes === 'number' && s.eta_minutes > 0)
                activity += ` \u00b7 about ${s.eta_minutes} min left`;
            if (!s.busy && str(s.install_tier) && typeof s.install_progress === 'number') {
                activity = str(s.install_text) || activity;
                progress = Math.min(Math.max(s.install_progress, 0), 1);
            }
        } else if (!this._app.exe) {
            activity = 'Run the app once, or set its path in Extension Settings.';
        }
        this._activityItem.label.text = activity;
        this._activityItem.visible = activity !== '';
        this._progressItem.visible = progress !== null;
        this._progress = progress ?? 0;
        this._applyProgress();

        const checkAge = GLib.get_real_time() / 1e6 - (Number(s.check_at) || 0);
        const checkText = running && str(s.check_result) && checkAge < CHECK_RESULT_FOR ? s.check_result : '';
        this._checkResultItem.label.text = checkText;
        this._checkResultItem.visible = checkText !== '';

        this._startItem.visible = !running;
        this._startItem.setSensitive(this._app.exe !== null);
        this._openItem.setSensitive(this._app.exe !== null);
        this._regenerateItem.setSensitive(running);
        this._liveItem.setSensitive(held);
        this._checkItem.setSensitive(running && !s.busy);
        this._icon.opacity = running ? 255 : 128;
    }

    _applyProgress() {
        this._fill.scale_x = this._progress;
    }

    /** Append one request line to the app's command.txt (it reads it about once a second). */
    _send(command) {
        const file = Gio.File.new_for_path(GLib.build_filenamev([this._app.dataDir, 'command.txt']));
        const bytes = new GLib.Bytes(new TextEncoder().encode(`${command}\n`));
        file.append_to_async(Gio.FileCreateFlags.NONE, GLib.PRIORITY_DEFAULT, this._cancellable, (f, res) => {
            try {
                const stream = f.append_to_finish(res);
                stream.write_bytes_async(bytes, GLib.PRIORITY_DEFAULT, this._cancellable, (s, r) => {
                    try {
                        s.write_bytes_finish(r);
                    } catch (e) {
                        this._failed(`Couldn\u2019t send \u201c${command}\u201d`, e);
                    }
                    s.close_async(GLib.PRIORITY_DEFAULT, null, (s2, r2) => {
                        try {
                            s2.close_finish(r2);
                        } catch {
                            // Already reported, or nothing to do.
                        }
                    });
                    this._refreshSoon();
                });
            } catch (e) {
                this._failed(`Couldn\u2019t send \u201c${command}\u201d`, e);
            }
        });
    }

    /** Start the app's program with these arguments, without waiting for it. */
    _launch(args) {
        if (!this._app.exe) {
            Main.notify('Bing Dynamic Desktop', 'Couldn\u2019t find the app. Run it once, or set its path in the extension\u2019s settings.');
            return;
        }
        try {
            const launcher = new Gio.SubprocessLauncher({flags: Gio.SubprocessFlags.NONE});
            launcher.set_cwd(GLib.path_get_dirname(this._app.exe));
            const proc = launcher.spawnv([this._app.exe, ...args]);
            // Collect it when it exits so it doesn't linger as a zombie.
            proc.wait_async(null, (p, res) => {
                try {
                    p.wait_finish(res);
                } catch {
                    // Nothing to do.
                }
            });
            this._refreshSoon();
        } catch (e) {
            this._failed('Couldn\u2019t start Bing Dynamic Desktop', e);
        }
    }

    _failed(what, error) {
        if (this._cancellable.is_cancelled())
            return;
        Main.notify('Bing Dynamic Desktop', `${what}: ${error.message}`);
    }

    destroy() {
        this._cancellable.cancel();
        if (this._timeoutId) {
            GLib.source_remove(this._timeoutId);
            this._timeoutId = 0;
        }
        if (this._soonId) {
            GLib.source_remove(this._soonId);
            this._soonId = 0;
        }
        if (this._configMonitor) {
            this._configMonitor.disconnectObject(this);
            this._configMonitor.cancel();
            this._configMonitor = null;
        }
        this.menu.disconnectObject(this);
        super.destroy();
    }
});

export default class BingDynamicDesktopExtension extends Extension {
    enable() {
        this._indicator = new Indicator(this);
        Main.panel.addToStatusArea(this.uuid, this._indicator);
    }

    disable() {
        this._indicator?.destroy();
        this._indicator = null;
    }
}
