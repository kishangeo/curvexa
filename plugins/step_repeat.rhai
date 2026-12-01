//! Step and Repeat (4 copies, 10 mm right)
// Copies each selected object four times, each 10 mm to the right of the last.
// Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
let made = [];
for id in selection() {
    let last = id;
    for i in 0..4 {
        last = duplicate(last);
        move_by(last, mm(10), 0.0);
        made.push(last);
    }
}
print(`Made ${made.len()} copies`);
