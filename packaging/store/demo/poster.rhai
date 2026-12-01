// Store screenshot demo: a travel poster. Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
let w = page_width(); let h = page_height();
let sky = rect(0.0, 0.0, w, h * 0.62); fill(sky, "#1d2b64"); no_outline(sky);
let glow = ellipse(w * 0.5, h * 0.6, w * 0.42, h * 0.14); fill(glow, "#f8a46b"); no_outline(glow); opacity(glow, 0.55);
let sun = ellipse(w * 0.5, h * 0.5, w * 0.17, w * 0.17); fill(sun, "#ffd166"); no_outline(sun);
for i in 0..40 {
    let x = (i * 137 % 100).to_float() / 100.0 * w;
    let y = (i * 59 % 100).to_float() / 100.0 * h * 0.38;
    let s = star(x, y, 2.5 + (i % 3).to_float(), 5, 0.45); fill(s, "#ffffff"); no_outline(s);
}
let far = path(`M 0 ${h*0.62} L ${w*0.18} ${h*0.44} L ${w*0.34} ${h*0.56} L ${w*0.55} ${h*0.38} L ${w*0.78} ${h*0.55} L ${w} ${h*0.42} L ${w} ${h*0.7} L 0 ${h*0.7} Z`);
fill(far, "#5b4b8a"); no_outline(far);
let near = path(`M 0 ${h*0.7} L ${w*0.25} ${h*0.55} L ${w*0.45} ${h*0.66} L ${w*0.7} ${h*0.5} L ${w} ${h*0.64} L ${w} ${h} L 0 ${h} Z`);
fill(near, "#2a1f4a"); no_outline(near);
let lake = rect(0.0, h * 0.8, w, h * 0.2); fill(lake, "#14213d"); no_outline(lake);
let t = text(w * 0.08, h * 0.88, "HIMALAYA", 64.0); fill(t, "#ffd166"); no_outline(t);
let t2 = text(w * 0.08, h * 0.93, "Night trek  -  October 2027", 18.0); fill(t2, "#e8e8f0"); no_outline(t2);
let card = rect(w * 0.76, h * 0.835, w * 0.17, w * 0.17); fill(card, "#ffffff"); no_outline(card);
let q = qr("https://example.org/trek", w * 0.775, h * 0.846, 2.2);
