//! Points along an edge turned into straight lines, corners and few curves.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use curvexa_core::fit;
use kurbo::{Affine, BezPath, Point, Shape as _, Vec2};

/// How closely to follow the points.
#[derive(Clone, Copy)]
pub struct Smooth {
    /// How far (px) a curve may be from them.
    pub tol: f64,
    /// 0..1: higher rounds more corners off.
    pub corners: f64,
    /// The points are on the steps of hard-edged pixels, up to half a pixel off.
    pub steps: bool,
    /// How far the points stay inside a right-angled corner, blurred as the picture is.
    pub blur: f64,
}

/// A straight line through `at`.
#[derive(Clone, Copy)]
pub struct Line {
    pub at: Point,
    pub way: Vec2,
}

impl Line {
    fn near(&self, p: Point) -> Point {
        self.at + self.way * (p - self.at).dot(self.way)
    }

    fn meets(&self, o: &Line) -> Option<Point> {
        let c = self.way.cross(o.way);
        (c.abs() > 0.05).then(|| self.at + self.way * ((o.at - self.at).cross(o.way) / c))
    }
}

/// Points `i` to `j` that lie on a line.
struct Seg {
    i: usize,
    j: usize,
    line: Line,
    len: f64,
}

enum Joint {
    One(Point),
    /// The two corners of a line's blunt end.
    Two(Point, Point),
}

/// The points of an edge, sorted into straight stretches.
pub struct Chain {
    pts: Vec<Point>,
    /// How long a line fits at each of them: the scale of what is there.
    span: Vec<f64>,
    closed: bool,
    segs: Vec<Seg>,
    tol: f64,
    /// How far (mean) points on a straight line may be from it.
    fine: f64,
    corners: f64,
    blur: f64,
    /// The ends it is given are only about there: a straight line keeps its way.
    pub loose: bool,
}

fn unit(v: Vec2) -> Vec2 {
    let l = v.hypot();
    if l > 1e-12 { v / l } else { Vec2::ZERO }
}

/// Sums over the first points, for lines through any stretch of them.
struct Sums(Vec<[f64; 5]>);

impl Sums {
    fn new(pts: &[Point]) -> Sums {
        let o = pts[0];
        let mut s = vec![[0.0; 5]];
        for p in pts {
            let (l, p) = (s[s.len() - 1], *p - o);
            s.push([l[0] + p.x, l[1] + p.y, l[2] + p.x * p.x, l[3] + p.x * p.y, l[4] + p.y * p.y]);
        }
        Sums(s)
    }

    /// The mean of points `i..=j`, and their spread: xx, xy, yy.
    fn spread(&self, i: usize, j: usize) -> (Vec2, f64, f64, f64) {
        let n = (j + 1 - i) as f64;
        let d = |k: usize| (self.0[j + 1][k] - self.0[i][k]) / n;
        let m = Vec2::new(d(0), d(1));
        (m, d(2) - m.x * m.x, d(3) - m.x * m.y, d(4) - m.y * m.y)
    }

    /// The mean square distance of points `i..=j` from the best line through them.
    fn off(&self, i: usize, j: usize) -> f64 {
        let (_, a, b, c) = self.spread(i, j);
        ((a + c - ((a - c).powi(2) + 4.0 * b * b).sqrt()) / 2.0).max(0.0)
    }

    fn line(&self, pts: &[Point], i: usize, j: usize) -> Line {
        let (m, a, b, c) = self.spread(i, j);
        let turn = 0.5 * (2.0 * b).atan2(a - c);
        let way = Vec2::from_angle(turn);
        Line { at: pts[0] + m, way: if way.dot(pts[j] - pts[i]) < 0.0 { -way } else { way } }
    }
}

/// The fewest straight stretches the points make, up to two left out where they join.
fn stretches(pts: &[Point], sums: &Sums, fine: f64) -> Vec<(usize, usize)> {
    const SKIP: f64 = 0.35;
    // Limitation: 1500 points at most in one search, joined up below; no edge needs longer ones to be found.
    const LONG: usize = 1500;
    let n = pts.len();
    // The best way to end just before point k: its cost, and the stretch it ends with.
    let mut best = vec![(f64::MAX, 0usize, 0usize); n + 1];
    best[0].0 = 0.0;
    let from = |best: &[(f64, usize, usize)], i: usize| (0..=2.min(i)).map(|s| (best[i - s].0 + s as f64 * SKIP, i - s)).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    let most = fine * fine;
    for i in 0..n {
        let (cost, back) = from(&best, i);
        if cost == f64::MAX {
            continue;
        }
        let mut bad = 0;
        for j in i + 1..n.min(i + LONG) {
            let off = sums.off(i, j);
            if off > most {
                bad += 1;
                if off > most * 9.0 || bad > 12 {
                    break;
                }
                continue;
            }
            bad = 0;
            // None far off on its own, either: a corner cut.
            if j - i < 48 {
                let l = sums.line(pts, i, j);
                if pts[i..=j].iter().any(|p| (*p - l.at).cross(l.way).abs() > (fine * 2.2).min(0.6)) {
                    continue;
                }
            }
            let c = cost + 1.0 + 0.5 * off / most;
            if c < best[j + 1].0 {
                best[j + 1] = (c, i, back);
            }
        }
    }
    let mut out = vec![];
    let mut k = from(&best, n).1;
    while k > 0 && best[k].0 < f64::MAX {
        out.push((best[k].1, k - 1));
        k = best[k].2;
    }
    out.reverse();
    let mut k = 1;
    while k < out.len() {
        if sums.off(out[k - 1].0, out[k].1) <= most * 0.5 && out[k].1 - out[k - 1].0 > LONG / 2 {
            out[k - 1].1 = out[k].1;
            out.remove(k);
        } else {
            k += 1;
        }
    }
    out
}

impl Chain {
    pub fn new(mut pts: Vec<Point>, closed: bool, o: &Smooth) -> Chain {
        pts.dedup_by(|a, b| (*a - *b).hypot() < 0.05);
        let n = pts.len();
        let mut c = Chain { span: vec![0.0; pts.len()], pts, closed, segs: vec![], tol: o.tol, fine: 0.1, corners: o.corners, blur: o.blur, loose: false };
        if n < 3 {
            return c;
        }
        // How much the points jump about.
        let mut jump: Vec<f64> = c.pts.windows(3).map(|w| (w[1] - w[0]).cross(unit(w[2] - w[0])).abs()).collect();
        let mid = jump.len() / 2;
        let noise = *jump.select_nth_unstable_by(mid, f64::total_cmp).1 / 0.6745 / 1.2247;
        c.fine = if o.steps { 0.3 } else { (0.07 + o.tol * 0.12).max(1.4 * noise).min(0.6) };
        c.tol = if o.steps { o.tol.max(0.6) } else { o.tol.max(3.0 * noise).min(o.tol.max(2.2 * o.blur)) };
        let mut sums = Sums::new(&c.pts);
        let mut s = stretches(&c.pts, &sums, c.fine);
        if closed && s.len() > 1 {
            // Round again from where two stretches meet.
            c.pts.rotate_left(s[s.len() / 2].0);
            sums = Sums::new(&c.pts);
            s = stretches(&c.pts, &sums, c.fine);
        }
        c.segs = s.into_iter().map(|(i, j)| Seg { i, j, line: sums.line(&c.pts, i, j), len: (c.pts[j] - c.pts[i]).hypot() }).collect();
        for s in &c.segs {
            c.span[s.i..=s.j].fill(s.len);
        }
        c
    }

    /// The line the edge starts (or ends) along.
    pub fn end(&self, last: bool) -> Option<Line> {
        let s = if last { self.segs.last() } else { self.segs.first() }?;
        // A short one is a bit of a curve: its direction at the end, not its mean.
        if s.len > 12.0 || self.segs.len() == 1 {
            return Some(s.line);
        }
        let (at, way) = local(&self.pts, &self.span, if last { self.pts.len() - 1 } else { 0 }, false);
        Some(Line { at, way })
    }

    fn joint(&self, a: &Seg, b: &Seg) -> Joint {
        let (pa, pb) = (self.pts[a.j], self.pts[b.i]);
        let mid = pa.midpoint(pb);
        let gap = (pb - pa).hypot();
        let meet = a.line.meets(&b.line);
        let turn = a.line.way.cross(b.line.way).atan2(a.line.way.dot(b.line.way)).abs();
        if turn > 2.2 {
            let axis = unit(a.line.way - b.line.way);
            let n = self.pts.len();
            let far = (0..=(b.i + n - a.j) % n).map(|k| (self.pts[(a.j + k) % n] - mid).dot(axis)).fold(0.0, f64::max);
            let most = (a.len.min(b.len) * 0.3).min(4.0);
            if let Some(m) = meet.filter(|m| ((*m - mid).dot(axis) - far) < most && (*m - mid).dot(axis) > far - 0.5) {
                return Joint::One(m);
            }
            let end = |l: &Line, d: f64| l.near(mid) + l.way * (far / l.way.dot(axis).abs().max(0.5) * d);
            return Joint::Two(end(&a.line, 1.0), end(&b.line, -1.0));
        }
        if let Some(m) = meet.filter(|m| (*m - mid).hypot() < (0.5 + 0.2 * a.len.min(b.len)).min(1.5) + gap) {
            return Joint::One(m);
        }
        // A long line does not turn away for a bit at its end.
        let (long, short) = if a.len > b.len { (a, b) } else { (b, a) };
        Joint::One(if long.len > 12.0 && long.len > 4.0 * short.len { long.line.near(mid) } else { mid })
    }

    /// The edge as lines and curves, between two points if it is not closed.
    pub fn path(&self, ends: Option<(Point, Point)>) -> BezPath {
        let mut out = BezPath::new();
        let m = self.segs.len();
        if let Some(dot) = self.dot().filter(|_| self.closed) {
            return dot;
        }
        if m == 0 || self.closed && m < 3 {
            // Next to nothing: as it is.
            let all = ends.map_or_else(|| self.pts.clone(), |(a, b)| vec![a, b]);
            for (k, p) in all.iter().enumerate() {
                if k == 0 { out.move_to(*p) } else { out.line_to(*p) }
            }
            if self.closed {
                out.close_path();
            }
            return out;
        }
        // Joint k is before stretch k; the last of an open edge is after its last stretch.
        let mut segs: Vec<Seg> = self.segs.iter().map(|s| Seg { ..*s }).collect();
        let joints = |segs: &[Seg]| -> Vec<Joint> {
            (0..=m)
                .map(|k| match ends {
                    Some((a, _)) if k == 0 => Joint::One(a),
                    Some((_, b)) if k == m => Joint::One(b),
                    _ => self.joint(&segs[(k + m - 1) % m], &segs[k % m]),
                })
                .collect()
        };
        let mut at = joints(&segs);
        let wide = self.fine * (7.5 + 10.5 * self.corners);
        let least = 0.3 + 0.6 * self.corners;
        let corner: Vec<bool> = (0..=m)
            .map(|k| {
                if !self.closed && (k == 0 || k == m) {
                    return true;
                }
                let (a, b) = (&segs[(k + m - 1) % m], &segs[k % m]);
                let Joint::One(v) = at[k] else { return true };
                let turn = a.line.way.cross(b.line.way).atan2(a.line.way.dot(b.line.way)).abs();
                let mid = |s: &Seg| self.pts[s.i].midpoint(self.pts[s.j]);
                let deep = (v - mid(a)).cross(unit(mid(b) - mid(a))).abs();
                // Round a corner the points come near it: the sharper, the less.
                let n = self.pts.len();
                let hull = (0..(b.i + n - a.j) % n).map(|q| fit::apart(v, self.pts[(a.j + q) % n], self.pts[(a.j + q + 1) % n])).fold(f64::MAX, f64::min);
                // (Lines this long along a bend would turn less than that.)
                let sure = a.len.min(b.len) > 32.0 * self.fine / least;
                (deep > wide && turn > least || turn > 1.3 && deep > 0.4) && (sure || hull < self.fine + self.blur * 0.707 / (turn / 2.0).cos().max(0.15))
            })
            .collect();
        let near = |k: usize, next: bool| -> bool {
            if next { corner[k + 1] || segs[(k + 1) % m].len < segs[k].len * 0.45 } else { corner[k] || segs[(k + m - 1) % m].len < segs[k].len * 0.45 }
        };
        let straight: Vec<bool> = (0..m).map(|k| near(k, false) && near(k, true) && (segs[k].len > 3.0 || corner[k] && corner[k + 1])).collect();
        // Where a straight line runs into a curve, it ends where the points begin to leave it.
        for k in (0..m).filter(|&k| straight[k] && !(corner[k] && corner[k + 1])) {
            let s = &mut segs[k];
            let (i, j) = (s.i, s.j);
            let part = (j - i) / 5;
            if part == 0 {
                continue;
            }
            let (a, b) = (if corner[k] { i } else { i + part }, if corner[k + 1] { j } else { j - part });
            s.line = Sums::new(&self.pts[a..=b]).line(&self.pts[a..=b], 0, b - a);
            let on = |q: &usize| (self.pts[*q] - s.line.at).cross(s.line.way).abs() < self.fine * 0.7;
            s.i = (i..a).rev().take_while(on).last().unwrap_or(a);
            s.j = (b + 1..=j).take_while(on).last().unwrap_or(b);
        }
        // Lines all but level or upright are that.
        for (s, _) in segs.iter_mut().zip(&straight).filter(|s| *s.1) {
            let (dx, dy) = (s.line.way.x.abs() * s.len, s.line.way.y.abs() * s.len);
            if dy < 0.15 + self.fine && dy < dx * 0.08 {
                s.line.way = Vec2::new(s.line.way.x.signum(), 0.0);
            } else if dx < 0.15 + self.fine && dx < dy * 0.08 {
                s.line.way = Vec2::new(0.0, s.line.way.y.signum());
            }
        }
        at = joints(&segs);
        if let Some((a, b)) = ends {
            for (k, joint, p) in [(0, 0, a), (m - 1, m, b)] {
                let on = segs[k].line.near(p);
                if straight[k] && self.loose {
                    at[joint] = Joint::One(on);
                } else if straight[k] && segs[k].len > 12.0 && (0.35..2.0).contains(&on.distance(p)) {
                    // Where areas meet: straight up to there, then to the point they share.
                    at[joint] = if joint == 0 { Joint::Two(a, on) } else { Joint::Two(on, b) };
                }
            }
        }
        let into = |k: usize| match at[k] { Joint::One(p) | Joint::Two(p, _) => p };
        let from = |k: usize| match at[k] { Joint::One(p) | Joint::Two(_, p) => p };

        // Where to start: at a corner, or a straight line.
        let Some(first) = (0..m).find(|&k| corner[k]).or((0..m).find(|&k| straight[k])) else {
            self.round(&mut out);
            return out;
        };
        let begin = if corner[first] { from(first) } else { segs[first].line.near(self.pts[segs[first].i]) };
        if let (false, Joint::Two(a, _)) = (self.closed, &at[0]) {
            out.move_to(*a);
            out.line_to(begin);
        } else {
            out.move_to(begin);
        }
        let mut here = begin;
        let mut k = first;
        while k < first + m {
            let s = &segs[k % m];
            if k > first && corner[k % m] {
                if let Joint::Two(_, p) = at[k % m] {
                    out.line_to(p);
                    here = p;
                }
            }
            if straight[k % m] {
                // From a straight line before it, with no corner between: round the points there.
                if k > first && !corner[k % m] && straight[(k - 1) % m] {
                    let (a, start) = (&segs[(k - 1) % m], s.line.near(self.pts[s.i]));
                    let n = self.pts.len();
                    let mut run = vec![here];
                    run.extend((1..(s.i + n - a.j) % n).map(|q| self.pts[(a.j + q) % n]));
                    run.push(start);
                    self.curve(&run, &vec![1.0; run.len()], Some(a.line.way), Some(-s.line.way), &mut out);
                }
                let to = if k + 1 == first + m && !corner[first] { None } else if corner[k % m + 1] { Some(into(k % m + 1)) } else { Some(s.line.near(self.pts[s.j])) };
                match to {
                    Some(to) => {
                        out.line_to(to);
                        here = to;
                    }
                    None => {} // Closed, and all of it one line: nothing left.
                }
                k += 1;
                continue;
            }
            // Curves up to the next corner or straight line.
            let mut e = k;
            while e + 1 < first + m && !corner[e % m + 1] && !straight[(e + 1) % m] {
                e += 1;
            }
            let t0 = (!corner[k % m]).then(|| segs[(k + m - 1) % m].line.way);
            let (to, t1) = if corner[e % m + 1] { (into(e % m + 1), None) } else { let l = &segs[(e + 1) % m]; (l.line.near(self.pts[l.i]), Some(-l.line.way)) };
            let n = self.pts.len();
            let (i, j) = (if t0.is_some() { segs[(k + m - 1) % m].j + 1 } else { s.i }, if t1.is_some() { segs[(e + 1) % m].i + n - 1 } else { segs[e % m].j });
            let (mut run, mut span) = (vec![here], vec![s.len]);
            let count = (j + n - i % n) % n;
            for q in (0..=count).map(|q| (i + q) % n).filter(|&q| (self.pts[q] - here).hypot() > 0.6 && (self.pts[q] - to).hypot() > 0.6) {
                run.push(self.pts[q]);
                span.push(self.span[q]);
            }
            run.push(to);
            span.push(segs[e % m].len);
            self.curve(&run, &span, t0, t1, &mut out);
            here = to;
            k = e + 1;
        }
        if self.closed {
            if let (true, Joint::Two(p, _)) = (corner[first], &at[first]) {
                if (*p - here).hypot() > 1e-6 {
                    out.line_to(*p);
                }
            }
            out.close_path();
        } else if let Joint::Two(_, b) = at[m] {
            out.line_to(b);
        }
        out
    }

    /// Curves through `run`, starting along `t0` and arriving against `t1` where those are known.
    fn curve(&self, run: &[Point], span: &[f64], t0: Option<Vec2>, t1: Option<Vec2>, out: &mut BezPath) {
        let n = run.len();
        if n < 3 {
            out.line_to(run[n - 1]);
            return;
        }
        let back: Vec<Point> = run.iter().rev().copied().collect();
        let (t0, t1) = (t0.unwrap_or_else(|| leave(run, span[0])), t1.unwrap_or_else(|| leave(&back, span[n - 1])));
        match fit::one(run, t0, t1, self.tol) {
            Ok(c) => out.curve_to(c.p1, c.p2, c.p3),
            Err(_) if n < 5 => {
                let c = run[n - 1] - run[0];
                let len = c.hypot() / 3.0;
                if t0.dot(c) > 0.0 && t1.dot(c) < 0.0 {
                    out.curve_to(run[0] + t0 * len, run[n - 1] + t1 * len, run[n - 1]);
                } else {
                    run[1..].iter().for_each(|p| out.line_to(*p));
                }
            }
            Err(split) => {
                let split = split.clamp((n / 6).max(2).min(n / 2), n - 1 - (n / 6).max(2).min(n / 2 - 1));
                let (p, t) = local(run, span, split, false);
                let t = if t == Vec2::ZERO { unit(run[split + 1] - run[split - 1]) } else { t };
                let mut run = run.to_vec();
                run[split] = p;
                self.curve(&run[..=split], &span[..=split], Some(t0), Some(-t), out);
                self.curve(&run[split..], &span[split..], Some(t), Some(t1), out);
            }
        }
    }

    /// So small a ring that its shape cannot be told: the ellipse that fills as much.
    fn dot(&self) -> Option<BezPath> {
        let n = self.pts.len();
        let long: f64 = (0..n).map(|i| self.pts[i].distance(self.pts[(i + 1) % n])).sum();
        if long > 18.0 * self.blur || n < 3 {
            return None;
        }
        let o = self.pts[0];
        let (mut area, mut c, mut xx, mut xy, mut yy) = (0.0, Vec2::ZERO, 0.0, 0.0, 0.0);
        for i in 0..n {
            let (p, q) = (self.pts[i] - o, self.pts[(i + 1) % n] - o);
            let d = p.cross(q);
            (area, c) = (area + d / 2.0, c + (p + q) * (d / 6.0));
            (xx, yy) = (xx + (p.x * p.x + p.x * q.x + q.x * q.x) * d / 12.0, yy + (p.y * p.y + p.y * q.y + q.y * q.y) * d / 12.0);
            xy += (p.x * q.y + 2.0 * p.x * p.y + 2.0 * q.x * q.y + q.x * p.y) * d / 24.0;
        }
        if area.abs() < 0.5 {
            return None;
        }
        let c = c / area;
        let (xx, xy, yy) = (xx / area - c.x * c.x, xy / area - c.x * c.y, yy / area - c.y * c.y);
        let (mean, d) = ((xx + yy) / 2.0, ((xx - yy) / 2.0).hypot(xy));
        let turn = Affine::translate(o.to_vec2() + c) * Affine::rotate(xy.atan2((xx - yy) / 2.0) / 2.0);
        let ring = turn * Affine::scale_non_uniform(2.0 * (mean + d).sqrt(), 2.0 * (mean - d).max(0.01).sqrt()) * kurbo::Circle::new(Point::ORIGIN, 1.0).to_path(0.05);
        Some(if ring.area() * area < 0.0 { ring.reverse_subpaths() } else { ring })
    }

    /// The whole ring as one smooth curve.
    fn round(&self, out: &mut BezPath) {
        let n = self.pts.len();
        let key = |k: usize, i: usize| [-self.pts[i].x, -self.pts[i].y, self.pts[i].x, self.pts[i].y][k];
        let mut cuts: Vec<usize> = (0..4).map(|k| (0..n).max_by(|&a, &b| key(k, a).total_cmp(&key(k, b))).unwrap()).collect();
        cuts.sort_unstable();
        cuts.dedup_by(|a, b| *a - *b < 2);
        if cuts.len() < 2 {
            cuts = vec![0, n / 2];
        }
        let knots: Vec<(Point, Vec2)> = cuts.iter().map(|&i| local(&self.pts, &self.span, i, true)).collect();
        out.move_to(knots[0].0);
        for (k, &i) in cuts.iter().enumerate() {
            let next = (k + 1) % cuts.len();
            let count = (cuts[next] + n - i - 1) % n;
            let mut run = vec![knots[k].0];
            run.extend((1..=count).map(|q| self.pts[(i + q) % n]));
            run.push(knots[next].0);
            let span: Vec<f64> = (0..=count + 1).map(|q| self.span[(i + q) % n]).collect();
            self.curve(&run, &span, Some(knots[k].1), Some(-knots[next].1), out);
        }
        out.close_path();
    }
}

/// The point and direction at `i`, from the points near it along the edge.
fn local(pts: &[Point], span: &[f64], i: usize, wrap: bool) -> (Point, Vec2) {
    let n = pts.len();
    let reach = (span[i] * 0.7).max(3.5);
    let mut near = vec![(0.0, pts[i])];
    for back in [true, false] {
        let (mut s, mut last) = (0.0, pts[i]);
        for k in 1..n.min(400) {
            let j = match (wrap, back) {
                (true, true) => (i + n - k) % n,
                (true, false) => (i + k) % n,
                (false, true) if k <= i => i - k,
                (false, false) if i + k < n => i + k,
                _ => break,
            };
            s += (pts[j] - last).hypot();
            last = pts[j];
            if s > reach && k > 2 {
                break;
            }
            near.push((if back { -s } else { s }, last));
        }
    }
    bend(&near)
}

/// The point and direction at 0 of a parabola through points at places along it.
fn bend(near: &[(f64, Point)]) -> (Point, Vec2) {
    let o = near[0].1;
    if near.len() < 4 {
        let (a, b) = (near.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap(), near.iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap());
        return (o, unit(b.1 - a.1));
    }
    let mut s = [0.0; 5];
    let mut t = [Vec2::ZERO; 3];
    for (v, p) in near {
        let mut q = 1.0;
        for k in 0..5 {
            s[k] += q;
            if k < 3 {
                t[k] += (*p - o) * q;
            }
            q *= v;
        }
    }
    let det = s[0] * (s[2] * s[4] - s[3] * s[3]) - s[1] * (s[1] * s[4] - s[3] * s[2]) + s[2] * (s[1] * s[3] - s[2] * s[2]);
    if det.abs() < 1e-9 {
        return (o, unit(near[near.len() - 1].1 - o));
    }
    let p: Vec2 = (t[0] * (s[2] * s[4] - s[3] * s[3]) - t[1] * (s[1] * s[4] - s[2] * s[3]) + t[2] * (s[1] * s[3] - s[2] * s[2])) / det;
    let w = (t[1] * (s[0] * s[4] - s[2] * s[2]) - t[0] * (s[1] * s[4] - s[3] * s[2]) - t[2] * (s[0] * s[3] - s[1] * s[2])) / det;
    // Too few points, or too close, for a parabola.
    if p.hypot() > 1.0 { (o, unit(near[near.len() - 1].1 - near.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1)) } else { (o + p, unit(w)) }
}

/// The direction in which `run` leaves its first point: that of a parabola from it through the next few.
fn leave(run: &[Point], span: f64) -> Vec2 {
    let (mut s2, mut s3, mut s4, mut a, mut b) = (0.0, 0.0, 0.0, Vec2::ZERO, Vec2::ZERO);
    let (mut s, mut n) = (0.0, 0);
    for w in run.windows(2) {
        s += (w[1] - w[0]).hypot();
        if s > (span * 1.4).max(6.0) && n > 2 {
            break;
        }
        let v = w[1] - run[0];
        s2 += s * s;
        s3 += s * s * s;
        s4 += s * s * s * s;
        a += v * s;
        b += v * (s * s);
        n += 1;
    }
    let det = s2 * s4 - s3 * s3;
    if n < 3 || det.abs() < 1e-9 { unit(run[1] - run[0]) } else { unit((a * s4 - b * s3) / det) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Points a pixel apart round `path`, each up to `off` from it.
    fn along(path: &BezPath, off: f64) -> Vec<Point> {
        let mut pts: Vec<Point> = vec![];
        let mut seed = 7u64;
        let mut first = None;
        kurbo::flatten(path.iter(), 0.001, |e| {
            if let Some(p) = e.end_point().or(first) {
                first = first.or(Some(p));
                let from = *pts.last().unwrap_or(&p);
                let n = ((p - from).hypot().floor() as usize).max(pts.is_empty() as usize);
                pts.extend((1..=n).map(|k| from.lerp(p, k as f64 / n as f64)));
            }
        });
        for p in &mut pts {
            for v in [&mut p.x, &mut p.y] {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *v += ((seed >> 40) as f64 / (1u64 << 24) as f64 - 0.5) * 2.0 * off;
            }
        }
        pts
    }

    #[test]
    fn lines_corners_and_curves_are_told_apart() {
        let o = Smooth { tol: 0.25, corners: 0.4, steps: false, blur: 0.4 };
        // A box: four lines, its corners where they were though the points stop short of them.
        let sq = kurbo::Rect::new(10.0, 20.0, 110.0, 70.0).to_path(0.1);
        let pts: Vec<Point> = along(&sq, 0.05).into_iter().filter(|p| ![(10.0, 20.0), (110.0, 20.0), (110.0, 70.0), (10.0, 70.0)].iter().any(|c| (*p - Point::from(*c)).hypot() < 0.8)).collect();
        let c = Chain::new(pts, true, &o).path(None);
        assert_eq!(c.segments().count(), 4, "{c:?}");
        let b = c.bounding_box();
        assert!((b.x0 - 10.0).abs() < 0.05 && (b.y0 - 20.0).abs() < 0.05 && (b.x1 - 110.0).abs() < 0.05 && (b.y1 - 70.0).abs() < 0.05, "{b:?}");
        // A circle: all curves, few of them, and as large as it was.
        for r in [4.0, 15.0, 80.0, 700.0] {
            let c = Chain::new(along(&kurbo::Circle::new((0.0, 0.0), r).to_path(1e-4), 0.05), true, &o).path(None);
            assert!(c.segments().all(|s| matches!(s, kurbo::PathSeg::Cubic(_))) && c.segments().count() <= 8, "{r}: {c:?}");
            assert!((c.area().abs() / (std::f64::consts::PI * r * r)).sqrt().mul_add(r, -r).abs() < 0.06, "{r}: {}", c.area());
        }
        // A box with round corners: lines that run into curves.
        let c = Chain::new(along(&kurbo::RoundedRect::new(0.0, 0.0, 100.0, 60.0, 12.0).to_path(1e-4), 0.03), true, &o).path(None);
        assert_eq!(c.segments().filter(|s| matches!(s, kurbo::PathSeg::Line(_))).count(), 4, "{c:?}");
        assert!(c.segments().count() <= 12, "{c:?}");
    }
}
