// 스파이크 1 확인 창: 웨이랜드로 들어오는 펜 이벤트의 필압·기울기·도구를 찍고, 필압만큼 굵게 그림.
// 그림 앱이 받는 것과 같은 길(웨이랜드 태블릿 프로토콜 → GTK)로 받음.
//   gjs -m crates/tabula-pen/examples/pen_view.js [모니터 커넥터, 예: Meta-0]
// 커넥터를 주면 그 모니터에 전체 화면으로 뜸 (가상 모니터 매핑 확인용).
import Gtk from 'gi://Gtk?version=4.0';
import Gdk from 'gi://Gdk?version=4.0';
import System from 'system';

const wantConnector = System.programArgs[0];

import Gio from 'gi://Gio';

// NON_UNIQUE: 이미 떠 있는 확인 창이 있어도 새로 띄움 (모니터별로 하나씩 띄울 수 있게)
const app = new Gtk.Application({application_id: 'org.tabula.PenView', flags: Gio.ApplicationFlags.NON_UNIQUE});

app.connect('activate', () => {
    const win = new Gtk.ApplicationWindow({application: app, title: 'tabula 펜 시험'});
    const area = new Gtk.DrawingArea({hexpand: true, vexpand: true});
    const dots = [];
    area.set_draw_func((_a, cr) => {
        cr.setSourceRGB(1, 1, 1);
        cr.paint();
        cr.setSourceRGB(0.1, 0.1, 0.1);
        for (const [x, y, p] of dots) {
            cr.arc(x, y, 0.5 + p * 10, 0, 2 * Math.PI);
            cr.fill();
        }
    });

    const stylus = new Gtk.GestureStylus();
    let stroke = null;
    const axis = (g, use) => {
        const [ok, v] = g.get_axis(use);
        return ok ? v : null;
    };
    const fmt = v => (v === null ? '없음' : v.toFixed(2));

    stylus.connect('proximity', g => {
        const tool = g.get_device_tool();
        const dev = g.get_device();
        print(`근접: 장치='${dev?.get_name()}' 도구=${tool ? tool.get_tool_type() : '없음'}`);
    });
    stylus.connect('down', () => {
        stroke = {n: 0, maxP: 0, tiltMin: Infinity, tiltMax: -Infinity, tiltY: null};
    });
    stylus.connect('motion', (g, x, y) => {
        const p = axis(g, Gdk.AxisUse.PRESSURE);
        const tx = axis(g, Gdk.AxisUse.XTILT);
        const ty = axis(g, Gdk.AxisUse.YTILT);
        if (stroke && p !== null) {
            stroke.n++;
            stroke.maxP = Math.max(stroke.maxP, p);
            if (tx !== null) {
                stroke.tiltMin = Math.min(stroke.tiltMin, tx);
                stroke.tiltMax = Math.max(stroke.tiltMax, tx);
            }
            stroke.tiltY = ty;
            dots.push([x, y, p]);
            area.queue_draw();
        }
    });
    stylus.connect('up', () => {
        if (stroke)
            print(`획: 이벤트 ${stroke.n}개, 필압 최대 ${fmt(stroke.maxP)}, 기울기X ${fmt(stroke.tiltMin)}~${fmt(stroke.tiltMax)}, 기울기Y ${fmt(stroke.tiltY)}`);
        stroke = null;
    });
    area.add_controller(stylus);

    win.set_child(area);
    let target = null;
    if (wantConnector) {
        const monitors = Gdk.Display.get_default().get_monitors();
        for (let i = 0; i < monitors.get_n_items(); i++) {
            const m = monitors.get_item(i);
            if (m.get_connector() === wantConnector)
                target = m;
        }
        if (!target)
            print(`모니터 ${wantConnector} 없음`);
    }
    if (target)
        win.fullscreen_on_monitor(target);
    else
        win.maximize();
    win.present();
    print(`확인 창 준비 (${target ? `${wantConnector} 전체 화면` : '기본 모니터'})`);
});

app.run([]);
