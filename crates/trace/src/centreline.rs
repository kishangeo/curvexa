//! Centreline tracing: line art, technical drawings and handwriting traced down the middle of each stroke, not round
//! its edges. The areas the outline tracer finds are sorted into strokes and filled shapes; the strokes are thinned to
//! a skeleton, whose false branches go and whose lines run on through crossings; the middle and the width of each
//! stroke then come from the picture's shading across it, so both are finer than a pixel.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use crate::regions::{NONE, Picture, Px, Regions, apart, look, processors, spread};
use crate::smooth::{Chain, Smooth};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, Point, Vec2};
use std::collections::HashMap;

/// A stroke down the middle of a line, in the traced picture's pixels.
pub struct Line {
    pub path: BezPath,
    pub width: f64,
    pub colour: Px,
    /// Ends cut off square (else round).
    pub square: bool,
}

/// How deep in its area each pixel lies (thirds of a pixel; those at the edge 0).
fn depth(area: &[u32], w: usize, h: usize) -> Vec<u16> {
    let mut d = vec![u16::MAX - 8; area.len()];
    let mut pass = |order: &mut dyn Iterator<Item = usize>, near: [(isize, isize, u16); 4]| {
        for i in order {
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            for (dx, dy, c) in near {
                let (nx, ny) = (x + dx, y + dy);
                let there = (nx >= 0 && ny >= 0 && nx < w as isize && ny < h as isize).then(|| ny as usize * w + nx as usize);
                d[i] = d[i].min(match there {
                    Some(j) if area[j] == area[i] => d[j] + c,
                    // (A corner of another area touches it only.)
                    _ => c - 3,
                });
            }
        }
    };
    pass(&mut (0..area.len()), [(-1, 0, 3), (0, -1, 3), (-1, -1, 4), (1, -1, 4)]);
    pass(&mut (0..area.len()).rev(), [(1, 0, 3), (0, 1, 3), (1, 1, 4), (-1, 1, 4)]);
    d
}

/// Which areas are filled shapes (dots, solid parts) rather than strokes.
pub fn fills(r: &Regions, k: f64) -> Vec<bool> {
    let deep = depth(&r.area, r.w, r.h);
    let mut most = vec![0u16; r.areas.len()];
    let mut mean = vec![0.0; r.areas.len()];
    for (a, d) in r.area.iter().zip(&deep) {
        most[*a as usize] = most[*a as usize].max(*d);
        mean[*a as usize] += *d as f64 / 3.0 / r.areas[*a as usize].1 as f64;
    }
    // (width, length)
    let of = |a: usize| {
        let w = 2.0 * most[a] as f64 / 3.0 + 1.5;
        (w, r.areas[a].1 as f64 / w)
    };
    let mut lines: Vec<(f64, f64)> = (1..r.areas.len()).filter(|&a| r.areas[a].0 != NONE).map(of).filter(|(w, l)| *l > 4.0 * w).collect();
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = lines.iter().map(|l| l.1).sum::<f64>() / 2.0;
    let mut sum = 0.0;
    let usual = lines.iter().find(|l| { sum += l.1; sum >= half }).map_or(0.0, |l| l.0);
    // A photo's dark parts hang together without being strokes: far thicker here than there.
    let widest = r.w.min(r.h) as f64 / 12.0;
    let broad = |a: usize| of(a).0 > (4.0 * usual).min(widest) || most[a] as f64 / 3.0 > 2.6 * mean[a] + 4.0 * k;
    // The bits of a colour that lines cut up are filled as its large ones are.
    let mut share: HashMap<u16, (usize, usize)> = HashMap::new();
    for a in 1..r.areas.len() {
        let e = share.entry(r.areas[a].0).or_default();
        *e = (e.0 + if broad(a) { r.areas[a].1 } else { 0 }, e.1 + r.areas[a].1);
    }
    let labels = share.keys().filter(|l| **l != NONE).count();
    (0..r.areas.len())
        .map(|a| a > 0 && r.areas[a].0 != NONE && (broad(a) || { let (w, l) = of(a); l < 2.0 * w } || labels > 1 && share[&r.areas[a].0].0 * 2 > share[&r.areas[a].0].1))
        .collect()
}

/// The pixels round one, clockwise from the one above.
const ROUND: [(isize, isize); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];

struct Mask {
    w: usize,
    h: usize,
    on: Vec<bool>,
}

impl Mask {
    fn at(&self, x: isize, y: isize) -> bool {
        x >= 0 && y >= 0 && x < self.w as isize && y < self.h as isize && self.on[y as usize * self.w + x as usize]
    }

    fn round(&self, i: usize) -> [bool; 8] {
        let (x, y) = ((i % self.w) as isize, (i / self.w) as isize);
        ROUND.map(|(dx, dy)| self.at(x + dx, y + dy))
    }

    fn near(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let n = self.round(i);
        (0..8).filter(move |&k| n[k]).map(move |k| (i as isize + ROUND[k].0 + ROUND[k].1 * self.w as isize) as usize)
    }

    /// Down to lines a pixel wide that hang together as before (Zhang and Suen).
    fn thin(&mut self) -> Vec<usize> {
        let mut left: Vec<usize> = (0..self.on.len()).filter(|&i| self.on[i]).collect();
        let turns = |n: &[bool; 8]| (0..8).filter(|&i| !n[i] && n[(i + 1) % 8]).count();
        loop {
            let before = left.len();
            for pass in 0..2 {
                let gone: Vec<usize> = left
                    .iter()
                    .copied()
                    .filter(|&i| {
                        let n = self.round(i);
                        let some = n.iter().filter(|v| **v).count();
                        let (c1, c2) = if pass == 0 { (n[0] && n[2] && n[4], n[2] && n[4] && n[6]) } else { (n[0] && n[2] && n[6], n[0] && n[4] && n[6]) };
                        (2..=6).contains(&some) && turns(&n) == 1 && !c1 && !c2
                    })
                    .collect();
                gone.iter().for_each(|&i| self.on[i] = false);
                left.retain(|&i| self.on[i]);
            }
            if left.len() == before {
                break;
            }
        }
        // Steps of slanting lines lose the pixels in their corners.
        for &i in &left {
            let n = self.round(i);
            let corner = (0..4).any(|k| n[2 * k] && n[(2 * k + 2) % 8] && !n[(2 * k + 4) % 8] && !n[(2 * k + 5) % 8] && !n[(2 * k + 6) % 8]);
            if corner {
                self.on[i] = false;
            }
        }
        left.retain(|&i| self.on[i]);
        left
    }
}

/// A line of the skeleton between two nodes (ends and meeting points), or a ring without any.
struct Edge {
    ends: [usize; 2],
    px: Vec<usize>,
}

/// The skeleton's nodes (their pixels) and the lines between them.
fn graph(m: &Mask, left: &[usize]) -> (Vec<Vec<usize>>, Vec<Edge>) {
    let mut node: HashMap<usize, usize> = HashMap::new();
    let mut nodes: Vec<Vec<usize>> = vec![];
    let degree = |i: usize| m.near(i).count();
    for &i in left.iter().filter(|&&i| degree(i) != 2) {
        if node.contains_key(&i) {
            continue;
        }
        // Meeting pixels side by side are one node.
        let (mut own, mut k) = (vec![i], 0);
        node.insert(i, nodes.len());
        while k < own.len() && degree(i) > 2 {
            for j in m.near(own[k]).filter(|&j| degree(j) > 2) {
                if let std::collections::hash_map::Entry::Vacant(e) = node.entry(j) {
                    e.insert(nodes.len());
                    own.push(j);
                }
            }
            k += 1;
        }
        nodes.push(own);
    }
    let mut seen = vec![false; m.on.len()];
    let mut edges = vec![];
    for (n, own) in nodes.iter().enumerate() {
        for &i in own {
            for first in m.near(i) {
                if let Some(&to) = node.get(&first) {
                    // Two nodes side by side, once.
                    if to > n {
                        edges.push(Edge { ends: [n, to], px: vec![i, first] });
                    }
                    continue;
                }
                if seen[first] {
                    continue;
                }
                let (mut px, mut at, mut last) = (vec![i, first], first, i);
                let to = loop {
                    seen[at] = true;
                    let Some(next) = m.near(at).find(|&j| j != last && !(px.len() == 2 && node.get(&j) == Some(&n))).or_else(|| m.near(at).find(|&j| j != last)) else { break n };
                    px.push(next);
                    if let Some(&to) = node.get(&next) {
                        break to;
                    }
                    if seen[next] {
                        break n;
                    }
                    (last, at) = (at, next);
                };
                edges.push(Edge { ends: [n, to], px });
            }
        }
    }
    for &i in left {
        if seen[i] || node.contains_key(&i) {
            continue;
        }
        let (mut px, mut at) = (vec![i], i);
        seen[i] = true;
        while let Some(next) = m.near(at).find(|&j| !seen[j]) {
            seen[next] = true;
            px.push(next);
            at = next;
        }
        edges.push(Edge { ends: [usize::MAX; 2], px });
    }
    (nodes, edges)
}

/// The strokes and the picture they are measured in.
struct Shading<'a> {
    p: &'a Picture,
    r: &'a Regions,
    colours: &'a [Px],
    fill: &'a [bool],
    /// How many times larger than the picture it came from.
    k: f64,
    /// Black and white: everything has this colour.
    one: Option<u16>,
}

impl Shading<'_> {
    fn index(&self, p: Point) -> Option<usize> {
        (p.x >= 0.0 && p.y >= 0.0 && p.x < self.p.w as f64 && p.y < self.p.h as f64).then(|| p.y as usize * self.p.w + p.x as usize)
    }

    /// On a stroke?
    fn ink(&self, p: Point) -> bool {
        self.index(p).is_some_and(|i| self.r.label[i] != NONE && !self.fill[self.r.area[i] as usize])
    }

    fn tint(&self, i: usize) -> u16 {
        self.one.unwrap_or(self.r.tint[i])
    }

    /// The picture between its pixels.
    fn at(&self, p: Point) -> [f64; 4] {
        let (x, y) = ((p.x - 0.5).clamp(0.0, self.p.w as f64 - 1.0), (p.y - 0.5).clamp(0.0, self.p.h as f64 - 1.0));
        let (i, j) = (x as usize, y as usize);
        let (fx, fy) = (x - i as f64, y - j as f64);
        let (i1, j1) = ((i + 1).min(self.p.w - 1), (j + 1).min(self.p.h - 1));
        let px = |x: usize, y: usize| self.p.px[y * self.p.w + x];
        let (a, b, c, d) = (px(i, j), px(i1, j), px(i, j1), px(i1, j1));
        std::array::from_fn(|n| (a[n] as f64 * (1.0 - fx) + b[n] as f64 * fx) * (1.0 - fy) + (c[n] as f64 * (1.0 - fx) + d[n] as f64 * fx) * fy)
    }

    /// How much of the way from `from` to the colour `to` it is there.
    fn share(&self, p: Point, from: Px, to: Px) -> f64 {
        let (c, mut up, mut down) = (self.at(p), 0.0, 1e-9);
        for n in 0..4 {
            let d = to[n] as f64 - from[n] as f64;
            (up, down) = (up + (c[n] - from[n] as f64) * d, down + d * d);
        }
        (up / down).clamp(0.0, 1.0)
    }

    /// How far a stroke of the colour `ink` reaches from `p` along `way`, and the colour beyond.
    fn reach(&self, p: Point, way: Vec2, ink: u16, most: f64) -> (f64, Px) {
        let mut s = 0.0;
        while s < most && self.ink(p + way * s) {
            s += 0.5;
        }
        let beyond = [1.5, 1.0, 0.5, 0.0].into_iter().find(|d| self.index(p + way * (s + d * self.k)).is_some() && !self.ink(p + way * (s + d * self.k)));
        let other = beyond.and_then(|d| self.index(p + way * (s + d * self.k))).map_or(self.colours[0], |i| self.colours[self.r.tint[i] as usize]);
        let ink = self.colours[ink as usize];
        let from = (s - 1.5 * self.k).max(0.0);
        let (mut sum, mut t) = (from, from + 0.125);
        while t < s + 1.5 * self.k && (t <= s || !self.ink(p + way * t)) {
            sum += 0.25 * self.share(p + way * t, other, ink);
            t += 0.25;
        }
        (sum, other)
    }
}

/// The way along points at one of them, seen `m` to either side.
fn way(pts: &[Point], i: usize, m: usize, ring: bool) -> Vec2 {
    let n = pts.len();
    let (a, b) = if ring { ((i + n - m.min(n / 4)) % n, (i + m.min(n / 4)) % n) } else { (i.saturating_sub(m), (i + m).min(n - 1)) };
    let v = pts[b] - pts[a];
    if v.hypot() > 0.0 { v.normalize() } else { Vec2::new(1.0, 0.0) }
}

/// An edge of the skeleton as measured: from its first end to its last.
struct Measured {
    pts: Vec<Point>,
    width: f64,
    tint: u16,
    /// At each end: a point there, the way out, and how much that turns for each pixel.
    out: [(Point, Vec2); 2],
    turn: [f64; 2],
}

/// The angle from one way to another.
fn angle(a: Vec2, b: Vec2) -> f64 {
    a.cross(b).atan2(a.dot(b))
}

/// The middle value of some, by weight of place.
fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied()
}

fn meet(a: (Point, Vec2), b: (Point, Vec2)) -> Option<Point> {
    let d = a.1.cross(b.1);
    (d.abs() > 0.2).then(|| a.0 + a.1 * ((b.0 - a.0).cross(b.1) / d))
}

/// The strokes of the areas that are not `fill`, down their middles, the lowest first.
pub fn lines(p: &Picture, r: &Regions, colours: &[Px], fill: &[bool], mono: bool, k: f64, fit: &Smooth) -> Vec<Line> {
    let on: Vec<bool> = r.area.iter().map(|&a| r.areas[a as usize].0 != NONE && !fill[a as usize]).collect();
    let deep = depth(&on.iter().map(|&o| o as u32).collect::<Vec<_>>(), r.w, r.h);
    let one = mono.then(|| {
        let mut n = vec![0usize; colours.len()];
        on.iter().enumerate().filter(|o| *o.1).for_each(|(i, _)| n[r.tint[i] as usize] += 1);
        (0..n.len()).max_by_key(|&c| n[c]).unwrap_or(0) as u16
    });
    let s = Shading { p, r, colours, fill, k, one };
    let mut m = Mask { w: r.w, h: r.h, on };
    let left = m.thin();
    let (nodes, mut edges) = graph(&m, &left);
    let half = |i: usize| deep[i] as f64 / 3.0 + 0.75;
    let spot = |i: usize| Point::new((i % r.w) as f64 + 0.5, (i / r.w) as f64 + 0.5);
    let length = |e: &Edge| e.px.windows(2).map(|w| spot(w[0]).distance(spot(w[1]))).sum::<f64>();
    let mut broad: Vec<f64> = nodes.iter().map(|n| n.iter().map(|&i| half(i)).fold(0.0, f64::max)).collect();
    let ends_at = |edges: &[Edge]| {
        let mut v: Vec<Vec<(usize, usize)>> = vec![vec![]; nodes.len()];
        for (e, edge) in edges.iter().enumerate().filter(|e| e.1.ends[0] != usize::MAX) {
            (0..2).for_each(|k| v[edge.ends[k]].push((e, k)));
        }
        v
    };
    let mut group: Vec<usize> = (0..nodes.len()).collect();
    fn top(g: &mut [usize], mut i: usize) -> usize {
        while g[i] != i {
            g[i] = g[g[i]];
            i = g[i];
        }
        i
    }
    loop {
        let before = edges.len();
        // Meeting points nearer to each other than the lines are wide are one crossing.
        let at = ends_at(&edges);
        edges.retain(|e| {
            let [a, b] = e.ends;
            let close = a != b && a != usize::MAX && at[a].len().min(at[b].len()) > 1 && at[a].len().max(at[b].len()) > 2 && length(e) < 1.2 * (broad[a] + broad[b]);
            if close {
                let (a, b) = (top(&mut group, a), top(&mut group, b));
                group[a] = b;
                broad[b] = broad[b].max(broad[a]);
            }
            // (Nor is a ring no larger than that one.)
            !close && !(a == b && a != usize::MAX && length(e) < 4.0 * broad[a])
        });
        edges.iter_mut().filter(|e| e.ends[0] != usize::MAX).for_each(|e| e.ends = e.ends.map(|n| top(&mut group, n)));
        // Short branches come from the corners and the roughness of an edge.
        let at = ends_at(&edges);
        let mut gone = vec![false; edges.len()];
        for here in at.iter().filter(|a| a.len() > 2) {
            let trunk = here.iter().max_by_key(|(e, _)| edges[*e].px.len()).and_then(|(e, _)| median(edges[*e].px.iter().map(|&i| half(i)).collect())).unwrap_or(1.0);
            let mut short: Vec<(f64, usize)> = here
                .iter()
                .filter(|(e, k)| at[edges[*e].ends[1 - k]].len() == 1)
                .map(|&(e, k)| (length(&edges[e]) + half(nodes[edges[e].ends[1 - k]][0]), e))
                .filter(|(l, _)| *l < 1.8 * trunk + 0.25 * k)
                .collect();
            // Two opposite each other are a bar across, as in a t.
            let arm = |e: usize| {
                let (px, k) = (&edges[e].px, (at[edges[e].ends[0]].len() > 1) as usize);
                let v = spot(px[(px.len() - 1) * k]) - spot(px[(px.len() - 1) * (1 - k)]);
                if v.hypot() > 0.0 { v.normalize() } else { v }
            };
            let bar: Vec<usize> = short
                .iter()
                .filter(|a| a.0 > 1.3 * trunk && short.iter().any(|b| b.0 > 1.3 * trunk && arm(a.1).dot(arm(b.1)) < -0.7))
                .map(|a| a.1)
                .collect();
            if bar.len() < here.len() {
                short.retain(|s| !bar.contains(&s.1));
            }
            short.sort_by(|a, b| a.0.total_cmp(&b.0));
            let keep = if short.len() == here.len() { 2 } else { 0 };
            short[..short.len() - keep].iter().for_each(|s| gone[s.1] = true);
        }
        let mut gone = gone.into_iter();
        edges.retain(|_| !gone.next().unwrap());
        if edges.len() == before {
            break;
        }
    }
    // Where only two pieces are left at one, they are a line.
    let mut at = ends_at(&edges);
    for n in 0..nodes.len() {
        let [(a, i), (b, j)] = at[n][..] else { continue };
        if a == b {
            continue;
        }
        let mut next = std::mem::take(&mut edges[b].px);
        if j == 1 {
            next.reverse();
        }
        if i == 0 {
            edges[a].px.reverse();
        }
        edges[a].px.extend(next);
        let ends = [edges[a].ends[1 - i], edges[b].ends[1 - j]];
        at[n].clear();
        if let Some(e) = at[ends[1]].iter_mut().find(|e| **e == (b, 1 - j)) {
            *e = (a, 1);
        }
        if let Some(e) = at[ends[0]].iter_mut().find(|e| **e == (a, 1 - i)) {
            *e = (a, 0);
        }
        edges[a].ends = ends;
    }
    edges.retain(|e| !e.px.is_empty());
    let mut middle = vec![(Vec2::ZERO, 0.0f64); nodes.len()];
    for (n, own) in nodes.iter().enumerate() {
        let e = &mut middle[top(&mut group, n)];
        own.iter().for_each(|&i| *e = (e.0 + spot(i).to_vec2(), e.1 + 1.0));
    }
    let middle: Vec<(Point, f64)> = middle.iter().zip(&broad).map(|(m, b)| ((m.0 / m.1.max(1.0)).to_point(), *b)).collect();
    let at = ends_at(&edges);

    let measured: Vec<Measured> = spread(edges.len(), processors().min(edges.len().div_ceil(16)), &|n| {
        let e = &edges[n];
        let ring = e.ends[0] == usize::MAX;
        let mut tints: HashMap<u16, usize> = HashMap::new();
        // Beside a crossing the skeleton is off the lines' middles.
        let clear = |i: &usize| ring || (0..2).all(|k| at[e.ends[k]].len() < 2 || spot(*i).distance(middle[e.ends[k]].0) > middle[e.ends[k]].1);
        let mut px: Vec<usize> = e.px.iter().copied().filter(clear).collect();
        if px.len() < 2 {
            px = e.px.clone();
        }
        px.iter().for_each(|&i| *tints.entry(s.tint(i)).or_default() += 1);
        let tint = tints.into_iter().max_by_key(|t| (t.1, t.0)).map_or(0, |t| t.0);
        let raw: Vec<Point> = px.iter().map(|&i| spot(i)).collect();
        let wide = median(px.iter().map(|&i| half(i)).collect()).unwrap_or(1.0);
        let m = ((1.5 * wide) as usize).clamp(3, 24);
        let (mut pts, mut widths) = (raw.clone(), vec![f64::MAX; raw.len()]);
        for _ in 0..2 {
            let from = pts.clone();
            for i in 0..raw.len() {
                let across = way(&from, i, m, ring).turn_90();
                let (a, b) = (s.reach(raw[i], across, tint, 3.0 * wide + 2.0).0, s.reach(raw[i], -across, tint, 3.0 * wide + 2.0).0);
                // In a bend of the line or beside another it says little.
                widths[i] = a + b;
                if a + b < 2.6 * wide + 1.5 * k {
                    pts[i] = raw[i] + across * ((a - b) / 2.0);
                }
            }
        }
        let width = median(widths.iter().copied().filter(|w| *w < 2.6 * wide + 1.5 * k).collect()).unwrap_or(2.0 * wide);
        // Up to where it stands clear of what it meets.
        let meets = |k: usize| !ring && at[e.ends[k]].len() > 1;
        let most = (pts.len().saturating_sub(4) / 2).min((5.0 * width) as usize + 2);
        let cut = |end: usize| {
            let at = |i: usize| widths[if end == 0 { i } else { widths.len() - 1 - i }];
            let near = median((0..widths.len().min(12 * wide as usize + 12)).map(at).collect()).unwrap_or(width).min(2.6 * wide);
            // (And past the blur of its edge.)
            let thick = |i: &usize| at(*i) > 1.12 * near + 0.1 * k;
            let close = (0..most.min((1.5 * width + 4.0 * k) as usize).min(widths.len() / 8)).rev().find(thick).map_or(0, |i| i + 1);
            if meets(end) { ((0..most).take_while(thick).count().max(close) + 2 * k as usize).min(most) } else { ((wide + k) as usize).min(most) }
        };
        let (a, b) = (cut(0), cut(1));
        let pts = pts[a..pts.len() - b].to_vec();
        let l = pts.len() - 1;
        let mut turn = [0.0; 2];
        let out = [(0, 0), (l, 1)].map(|(a, end)| {
            let inward = |n: usize| if end == 0 { n } else { l - n };
            // As far as the line is straight from there; at least a little.
            let straight = |n: &usize| {
                let v = pts[inward(*n)] - pts[a];
                let step = (*n / 8).max(1);
                (step..*n).step_by(step).all(|i| (pts[inward(i)] - pts[a]).cross(v).abs() < 0.3 * k * v.hypot())
            };
            let far = [32, 16, 8, 4].into_iter().map(|n| (n * m).min(l)).find(|n| *n > 2 && straight(n)).unwrap_or((2 * m).min(l));
            let b = inward(far);
            let v = pts[a] - pts[b];
            let long = v.hypot();
            let v = if long > 0.0 { v / long } else { Vec2::new(1.0, 0.0) };
            let c = pts[(a + b) / 2];
            let bend = if far > 3 { angle(c - pts[b], pts[a] - c) } else { 0.0 };
            // On a curve the way at its very end.
            if bend.abs() > 0.12 && long > 0.0 {
                turn[end] = bend / (long / 2.0);
                return (pts[a], (Affine::rotate(bend) * v.to_point()).to_vec2());
            }
            let mid = pts[a.min(b)..=a.max(b)].iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / (far + 1) as f64;
            (if far > 2 { mid.to_point() + v * (pts[a] - mid.to_point()).dot(v) } else { pts[a] }, v)
        });
        Measured { pts, width, tint, out, turn }
    });

    // Lines that go straight on through a crossing are one.
    type End = (usize, usize);
    let mut on: HashMap<End, (End, Option<Point>)> = HashMap::new();
    // Two lines that cross at a small angle run together for a while: a line of its own in the skeleton.
    let mut both = vec![false; edges.len()];
    for (e, edge) in edges.iter().enumerate().filter(|e| e.1.ends[0] != usize::MAX && e.1.ends[0] != e.1.ends[1]) {
        let [a, b] = edge.ends.map(|n| at[n].iter().copied().filter(|o| o.0 != e).collect::<Vec<End>>());
        if a.len() != 2 || b.len() != 2 || a.iter().chain(&b).any(|o| on.contains_key(o) || both[o.0]) || length(edge) > 16.0 * measured[e].width {
            continue;
        }
        let straight = |a: End, b: End| {
            let ((p, v), (q, u)) = (measured[a.0].out[a.1], measured[b.0].out[b.1]);
            let c = (q - p).normalize();
            v.dot(c).min(-u.dot(c)) - 0.02 * (measured[a.0].tint != measured[b.0].tint) as u8 as f64
        };
        let pair = |k: usize| straight(a[0], b[k]).min(straight(a[1], b[1 - k]));
        let k = (pair(1) > pair(0)) as usize;
        if pair(k) > 0.95 {
            for (a, b) in [(a[0], b[k]), (a[1], b[1 - k])] {
                on.insert(a, (b, None));
                on.insert(b, (a, None));
            }
            both[e] = true;
        }
    }
    let at: Vec<Vec<End>> = at.into_iter().map(|a| a.into_iter().filter(|e| !both[e.0]).collect()).collect();
    let mut stop: HashMap<End, Point> = HashMap::new();
    for (n, here) in at.iter().enumerate().filter(|a| a.1.len() > 1) {
        let out = |e: &End| measured[e.0].out[e.1];
        let mut pairs: Vec<(f64, End, End)> = vec![];
        let here: Vec<End> = here.iter().copied().filter(|e| !on.contains_key(e)).collect();
        for (i, a) in here.iter().enumerate() {
            for b in &here[i + 1..] {
                let (p, q) = (&measured[a.0], &measured[b.0]);
                let straight = -out(a).1.dot(out(b).1);
                let ratio = (p.width / q.width).max(q.width / p.width);
                let short = p.pts.len().min(q.pts.len()) as f64 <= 3.0 * p.width.max(q.width);
                if here.len() == 2 || straight > 0.8 && ratio < if short { 2.5 } else { 1.6 } {
                    pairs.push((straight - 0.4 * (p.tint != q.tint) as u8 as f64 - 0.4 * (ratio - 1.0), *a, *b));
                }
            }
        }
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (o, near) = (middle[n].0, 2.0 * middle[n].1 + 1.0);
        let mut through = None;
        for (_, a, b) in pairs {
            if on.contains_key(&a) || on.contains_key(&b) {
                continue;
            }
            // A corner, unless the lines curve that way themselves.
            let (ta, tb) = (measured[a.0].turn[a.1], measured[b.0].turn[b.1]);
            let turn = angle(out(&a).1, -out(&b).1);
            let gap = out(&a).0.distance(out(&b).0);
            let bend = (turn.abs() > 0.3 && (ta - tb) / 2.0 * gap * turn.signum() < 0.4 * turn.abs()).then(|| meet(out(&a), out(&b)).filter(|p| p.distance(o) < near)).flatten();
            on.insert(a, (b, bend));
            on.insert(b, (a, bend));
            let v = out(&a).0 - out(&b).0;
            through = through.or((bend.is_none() && v.hypot() > 0.0).then(|| (out(&a).0, v.normalize())));
        }
        // The others end on it, or where they come together.
        let rest: Vec<End> = here.iter().copied().filter(|e| !on.contains_key(e)).collect();
        let (mut a, mut b, mut c, mut v) = (0.03, 0.0, 0.03, Vec2::ZERO);
        for e in &rest {
            let (p, d) = out(e);
            let q = d.turn_90();
            (a, b, c, v) = (a + q.x * q.x, b + q.x * q.y, c + q.y * q.y, v + q * q.dot(p - o));
        }
        let det = a * c - b * b;
        let common = o + Vec2::new((v.x * c - v.y * b) / det, (v.y * a - v.x * b) / det);
        let common = if common.distance(o) < near { common } else { o };
        for e in rest {
            stop.insert(e, through.and_then(|t| meet(out(&e), t)).filter(|p| p.distance(o) < near).unwrap_or(common));
        }
    }

    // Free ends: where the ink ends, and whether it does so squarely.
    let free = |e: End| edges[e.0].ends[0] != usize::MAX && !both[e.0] && !on.contains_key(&e) && !stop.contains_key(&e);
    let tips: HashMap<End, (Point, Option<f64>)> = (0..edges.len())
        .flat_map(|e| [(e, 0), (e, 1)])
        .filter(|&e| free(e))
        .map(|e| {
            let (m, (p, v)) = (&measured[e.0], measured[e.0].out[e.1]);
            let (far, other) = s.reach(p, v, m.tint, 2.0 * m.width + 2.0);
            let tip = p + v * far;
            let full = (m.width > 2.5 * k).then(|| {
                let (mut sum, mut n) = (0.0, 0.0);
                for i in 0..6 {
                    for j in 0..12 {
                        let q = tip - v * (m.width * (i as f64 + 0.5) / 12.0) + v.turn_90() * (m.width * ((j as f64 + 0.5) / 12.0 - 0.5));
                        (sum, n) = (sum + s.share(q, other, colours[m.tint as usize]), n + 1.0);
                    }
                }
                sum / n
            });
            (e, (tip, full))
        })
        .collect();
    let square = median(tips.values().filter_map(|t| t.1).collect()).is_some_and(|f| f > 0.87);

    // The edges in a row, from an end; then those that go round.
    let mut used = vec![false; edges.len()];
    let mut runs: Vec<(Vec<End>, bool)> = vec![];
    let starts: Vec<End> = (0..edges.len()).flat_map(|e| [(e, 0), (e, 1)]).collect();
    for ring in [false, true] {
        for &from in &starts {
            if used[from.0] || both[from.0] || !ring && (on.contains_key(&from) || edges[from.0].ends[0] == usize::MAX) {
                continue;
            }
            let mut run = vec![];
            let mut e = from;
            while !used[e.0] {
                used[e.0] = true;
                run.push(e);
                match on.get(&(e.0, 1 - e.1)) {
                    Some((next, _)) => e = *next,
                    None => break,
                }
            }
            runs.push((run, ring));
        }
    }
    let mut out: Vec<(Line, usize)> = spread(runs.len(), processors().min(runs.len().div_ceil(16)), &|n| {
        let (run, ring) = &runs[n];
        let mut pts: Vec<Point> = vec![];
        let to = |pts: &mut Vec<Point>, p: Point| {
            let Some(&a) = pts.last() else { return };
            let steps = a.distance(p).ceil() as usize;
            (1..steps).for_each(|i| pts.push(a.lerp(p, i as f64 / steps as f64)));
        };
        // Across a crossing, from one line's end on into the other.
        let over = |pts: &mut Vec<Point>, a: (Point, Vec2), b: (Point, Vec2)| {
            let d = a.0.distance(b.0);
            let c = CubicBez::new(a.0, a.0 + a.1 * d / 3.0, b.0 + b.1 * d / 3.0, b.0);
            (1..d.ceil() as usize).for_each(|i| pts.push(c.eval(i as f64 / d.ceil())));
        };
        for (i, e) in run.iter().enumerate() {
            let mut own = measured[e.0].pts.clone();
            if e.1 == 1 {
                own.reverse();
            }
            if i > 0 {
                if let Some(corner) = on.get(e).and_then(|o| o.1) {
                    to(&mut pts, corner);
                    pts.push(corner);
                    to(&mut pts, own[0]);
                } else {
                    let before = run[i - 1];
                    over(&mut pts, measured[before.0].out[1 - before.1], measured[e.0].out[e.1]);
                }
            }
            pts.extend(own);
        }
        // As wide as it is halfway along.
        let mut parts: Vec<(f64, usize)> = run.iter().map(|e| (measured[e.0].width, measured[e.0].pts.len())).collect();
        parts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut left = parts.iter().map(|p| p.1).sum::<usize>() / 2;
        let width = parts.iter().find(|p| { let here = left < p.1; left = left.saturating_sub(p.1); here }).unwrap_or(&parts[0]).0;
        let mut tints: HashMap<u16, usize> = HashMap::new();
        run.iter().for_each(|e| *tints.entry(measured[e.0].tint).or_default() += measured[e.0].pts.len());
        let tint = tints.into_iter().max_by_key(|t| (t.1, t.0)).map_or(0, |t| t.0) as usize;
        let (first, last) = (run[0], (run[run.len() - 1].0, 1 - run[run.len() - 1].1));
        // Where strokes come together without one running on, round ends close the notch between them.
        let square = square && !*ring && [first, last].iter().all(|e| tips.contains_key(e) || at[edges[e.0].ends[e.1]].iter().any(|o| on.contains_key(o)));
        let path = if *ring {
            if run.len() > 1 || edges[run[0].0].ends[0] != usize::MAX {
                let start = pts[0];
                match on.get(&first).and_then(|o| o.1) {
                    Some(corner) => {
                        to(&mut pts, corner);
                        pts.push(corner);
                        to(&mut pts, start);
                    }
                    None => over(&mut pts, measured[last.0].out[last.1], measured[first.0].out[first.1]),
                }
            }
            Chain::new(pts, true, fit).path(None)
        } else {
            let end = |e: End, near: Point| match tips.get(&e) {
                Some((tip, _)) => *tip - measured[e.0].out[e.1].1 * if square { 0.0 } else { (width / 2.0).min(tip.distance(near)) },
                None => stop.get(&e).copied().unwrap_or(near),
            };
            let (a, b) = (end(first, pts[0]), end(last, pts[pts.len() - 1]));
            // The measured points up to those ends.
            let (v, u) = (measured[first.0].out[first.1].1, measured[last.0].out[last.1].1);
            let inside: Vec<Point> = pts.iter().copied().filter(|p| (*p - a).dot(v) < -0.5 || (*p - a).hypot() > 4.0 * width).filter(|p| (*p - b).dot(u) < -0.5 || (*p - b).hypot() > 4.0 * width).collect();
            let mut pts = vec![a];
            for p in inside {
                if pts.len() == 1 {
                    to(&mut pts, p);
                }
                pts.push(p);
            }
            to(&mut pts, b);
            pts.push(b);
            if pts.len() > 4 {
                let mut c = Chain::new(pts, false, fit);
                c.loose = true;
                c.path(Some((a, b)))
            } else {
                let mut p = BezPath::new();
                p.move_to(a);
                p.line_to(b);
                p
            }
        };
        (Line { path, width, colour: colours[tint], square }, tint)
    });
    // The faintest on the paper lie lowest, as grid lines do.
    let mut paper = vec![0usize; colours.len()];
    (0..r.label.len()).step_by(7).filter(|&i| r.label[i] == NONE).for_each(|i| paper[r.tint[i] as usize] += 1);
    let paper = look(colours[(0..paper.len()).max_by_key(|&c| paper[c]).unwrap_or(0)]);
    let clear = |l: &(Line, usize)| apart(look(colours[l.1]), paper);
    out.sort_by(|a, b| clear(a).total_cmp(&clear(b)).then(a.1.cmp(&b.1)));
    let mut out: Vec<Line> = out.into_iter().map(|l| l.0).collect();
    // Widths that differ by less than they can be told apart are one.
    let mut order: Vec<usize> = (0..out.len()).collect();
    order.sort_by(|a, b| out[*a].width.total_cmp(&out[*b].width));
    let mut i = 0;
    while i < order.len() {
        let first = out[order[i]].width;
        let j = i + order[i..].iter().take_while(|n| out[**n].width <= first * 1.06 + 0.1 * k).count();
        let length = |n: usize| out[n].path.segments().map(|s| (s.end() - s.start()).hypot()).sum::<f64>() + 0.1;
        let (sum, all) = order[i..j].iter().fold((0.0, 0.0), |s, &n| (s.0 + out[n].width * length(n), s.1 + length(n)));
        order[i..j].iter().for_each(|&n| out[n].width = sum / all);
        i = j;
    }
    out
}
