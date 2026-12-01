//! Page Frame with Corner Marks
// Draws a thin frame 5 mm inside the page edge and corner marks just outside it.
// Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
let w = page_width();
let h = page_height();
let m = mm(5);
let frame = rect(m, m, w - 2.0 * m, h - 2.0 * m);
outline(frame, 0.25, "#808080");
let marks = [frame];
for c in [[m, m, -1.0, -1.0], [w - m, m, 1.0, -1.0], [m, h - m, -1.0, 1.0], [w - m, h - m, 1.0, 1.0]] {
    let x = c[0]; let y = c[1]; let sx = c[2]; let sy = c[3];
    marks.push(line(x + sx * mm(1), y, x + sx * mm(4), y));
    marks.push(line(x, y + sy * mm(1), x, y + sy * mm(4)));
}
for id in marks { if id != frame { outline(id, 0.25, "#000000"); } }
let g = group(marks);
select([g]);
print("Frame and marks drawn");
