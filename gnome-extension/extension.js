// tabula 빠른 설정 토글 (GNOME 50).
//
// 데몬(tabulad)의 세션 버스 인터페이스 org.tabula.Daemon1을 조종함:
//   속성 Mode (off | uc | sidecar), 메서드 SetMode(s) · Devices() → a(sssb), 시그널 DevicesChanged
// 버튼을 누르면 끔 ↔ 마지막으로 쓴 모드, 펼치면 모드를 고름. 데몬이 없으면 "데몬 꺼짐".

import GObject from 'gi://GObject';
import Gio from 'gi://Gio';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {QuickMenuToggle, SystemIndicator} from 'resource:///org/gnome/shell/ui/quickSettings.js';

const BUS_NAME = 'org.tabula.Daemon';
const OBJECT_PATH = '/org/tabula/Daemon';
const ICON = 'input-tablet-symbolic';

const DaemonProxy = Gio.DBusProxy.makeProxyWrapper(`
<node>
  <interface name="org.tabula.Daemon1">
    <property name="Mode" type="s" access="read"/>
    <method name="SetMode"><arg type="s" direction="in"/></method>
    <method name="Devices"><arg type="a(sssb)" direction="out"/></method>
    <signal name="DevicesChanged"/>
  </interface>
</node>`);

// [모드, 이름, 아직 없는 기능이면 true]
const MODES = [
    ['off', '끔', false],
    ['uc', '유니버설 컨트롤', false],
    ['sidecar', '사이드카 (준비 중)', true],
];

const TabulaToggle = GObject.registerClass(
class TabulaToggle extends QuickMenuToggle {
    _init(panelIcon) {
        super._init({title: 'tabula', iconName: ICON, toggleMode: false});
        this._panelIcon = panelIcon;
        this._proxy = null;
        this._proxySignals = [];
        this._mode = 'off';
        this._lastOn = 'uc';
        // (id, 이름, 종류, 연결됨)
        this._devices = [];

        this.menu.setHeader(ICON, 'tabula', '');
        this._items = new Map();
        for (const [mode, label, notYet] of MODES) {
            const item = new PopupMenu.PopupMenuItem(label);
            item.connect('activate', () => this._setMode(mode));
            item._notYet = notYet;
            this.menu.addMenuItem(item);
            this._items.set(mode, item);
        }
        this.connect('clicked', () => this._setMode(this._mode === 'off' ? this._lastOn : 'off'));

        this._cancellable = new Gio.Cancellable();
        this._watchId = Gio.bus_watch_name(
            Gio.BusType.SESSION, BUS_NAME, Gio.BusNameWatcherFlags.NONE,
            () => this._onDaemonAppeared(),
            () => this._onDaemonVanished());
        this._sync();
    }

    _onDaemonAppeared() {
        new DaemonProxy(Gio.DBus.session, BUS_NAME, OBJECT_PATH, (proxy, error) => {
            if (error) {
                if (!error.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                    console.warn(`tabula: D-Bus proxy failed: ${error.message}`);
                return;
            }
            this._dropProxy();
            this._proxy = proxy;
            this._proxySignals = [
                ['notify', proxy.connect('g-properties-changed', () => this._sync())],
                ['dbus', proxy.connectSignal('DevicesChanged', () => this._refreshDevices())],
            ];
            this._refreshDevices();
        }, this._cancellable);
    }

    _onDaemonVanished() {
        this._dropProxy();
        this._devices = [];
        this._sync();
    }

    _dropProxy() {
        if (!this._proxy)
            return;
        for (const [kind, id] of this._proxySignals) {
            if (kind === 'dbus')
                this._proxy.disconnectSignal(id);
            else
                this._proxy.disconnect(id);
        }
        this._proxySignals = [];
        this._proxy = null;
    }

    async _refreshDevices() {
        const proxy = this._proxy;
        if (proxy) {
            try {
                [this._devices] = await proxy.DevicesAsync();
            } catch (e) {
                console.warn(`tabula: Devices() failed: ${e.message}`);
            }
        }
        this._sync();
    }

    async _setMode(mode) {
        if (!this._proxy)
            return;
        try {
            await this._proxy.SetModeAsync(mode);
        } catch (e) {
            console.warn(`tabula: SetMode(${mode}) failed: ${e.message}`);
        }
    }

    _sync() {
        const running = this._proxy !== null;
        this._mode = running ? (this._proxy.Mode ?? 'off') : 'off';
        if (this._mode !== 'off')
            this._lastOn = this._mode;

        const tablet = this._devices.find(d => d[3]);
        const where = tablet ? `${tablet[1]} 연결됨` : '연결된 태블릿 없음';
        const modeLabel = MODES.find(([m]) => m === this._mode)?.[1] ?? this._mode;

        this.checked = running && this._mode !== 'off';
        this.subtitle = !running ? '데몬 꺼짐' : this._mode === 'off' ? where : modeLabel;
        this.menu.setHeader(ICON, 'tabula', running ? where : 'tabulad가 꺼져 있어요');
        for (const [mode, item] of this._items) {
            item.setOrnament(running && mode === this._mode
                ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
            item.sensitive = running && !item._notYet;
        }
        this._panelIcon.visible = this.checked;
    }

    destroy() {
        this._cancellable.cancel();
        Gio.bus_unwatch_name(this._watchId);
        this._dropProxy();
        super.destroy();
    }
});

const TabulaIndicator = GObject.registerClass(
class TabulaIndicator extends SystemIndicator {
    _init() {
        super._init();
        const icon = this._addIndicator();
        icon.icon_name = ICON;
        icon.visible = false;
        this.quickSettingsItems.push(new TabulaToggle(icon));
    }

    destroy() {
        this.quickSettingsItems.forEach(item => item.destroy());
        super.destroy();
    }
});

export default class TabulaExtension extends Extension {
    enable() {
        this._indicator = new TabulaIndicator();
        Main.panel.statusArea.quickSettings.addExternalIndicator(this._indicator);
    }

    disable() {
        this._indicator?.destroy();
        this._indicator = null;
    }
}
