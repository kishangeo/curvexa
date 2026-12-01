// Store screenshot demo: a carton dieline with dimensions. Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
let box = tuck_box(45.0, 30.0, 90.0);
let b = bbox(box);
move_by(box, mm(22.0) - b.x, mm(40.0) - b.y);
let b = bbox(box);
dimension("horizontal", b.x, b.y - 18.0, b.x + b.w, b.y - 18.0);
dimension("vertical", b.x - 18.0, b.y, b.x - 18.0, b.y + b.h);
let t = text(mm(22.0), mm(20.0), "Tea carton  45 x 30 x 90 mm", 18.0);
let code = barcode("EAN-13", "590123412345", mm(130.0), b.y + b.h + 30.0, 1.3, 45.0);
