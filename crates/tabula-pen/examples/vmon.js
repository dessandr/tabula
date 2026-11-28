// 스파이크 1·M3 시험: Mutter ScreenCast RecordVirtual로 가상 모니터를 만들고 PipeWire 노드 번호를 찍음.
//   gjs -m crates/tabula-pen/examples/vmon.js
// 노드를 누군가 받아가야(pipewiresrc) 모니터가 생김. 이 스크립트가 끝나면 모니터도 사라짐.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

const NAME = 'org.gnome.Mutter.ScreenCast';
const bus = Gio.DBus.session;
const call = (path, iface, method, params, type) =>
    bus.call_sync(NAME, path, iface, method, params,
        type ? new GLib.VariantType(type) : null, Gio.DBusCallFlags.NONE, -1, null);

const [session] = call('/org/gnome/Mutter/ScreenCast', NAME, 'CreateSession',
    new GLib.Variant('(a{sv})', [{}]), '(o)').deepUnpack();
// cursor-mode 1 = 화면에 커서를 그려 넣음 (펜·마우스 커서가 영상에 보이게)
const [stream] = call(session, `${NAME}.Session`, 'RecordVirtual',
    new GLib.Variant('(a{sv})', [{'cursor-mode': new GLib.Variant('u', 1)}]), '(o)').deepUnpack();
bus.signal_subscribe(NAME, `${NAME}.Stream`, 'PipeWireStreamAdded', stream, null,
    Gio.DBusSignalFlags.NONE, (_c, _s, _p, _i, _n, params) => {
        const [node] = params.deepUnpack();
        print(`NODE ${node}`);
    });
call(session, `${NAME}.Session`, 'Start', null, null);
print(`session ${session} stream ${stream}`);
new GLib.MainLoop(null, false).run();
