//! Hidden concentration in a network of companies (GraphAlpha plan GDR4, GDR5). Pure functions of a snapshot, so a figure
//! can be replayed; no database plugin is asked.
//!
//! - Groups: Louvain (Blondel, Guillaume, Lambiotte & Lefebvre 2008), several starts, the best modularity
//!   Q = Σ_c [L_c/m − (D_c/2m)²] (Newman & Girvan 2004).
//! - Importance: PageRank, damping .85 (Brin & Page 1998).
//! - A shock: loss₁ = s, lossₖ₊₁ = s + φ·W·lossₖ with φ < 1 and rows of W adding up to at most 1, so it ends at
//!   (I − φW)⁻¹s (Leontief).

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub mod features;
pub mod net;

/// A link between two nodes and its strength, above 0.
pub type Link = (usize, usize, f64);

fn check(n: usize, links: &[Link]) -> Result<(), String> {
    if n == 0 || n > 20_000 || links.len() > 2_000_000 {
        return Err("a network of 1 to 20,000 nodes is needed".into());
    }
    if links.iter().any(|(a, b, w)| *a >= n || *b >= n || !(w.is_finite() && *w > 0.0)) {
        return Err("a link names a node that is not there, or has no strength above zero".into());
    }
    Ok(())
}

/// Shared neighbours over all neighbours of two nodes.
pub fn jaccard(a: &BTreeSet<usize>, b: &BTreeSet<usize>) -> f64 {
    let all = a.union(b).count();
    if all == 0 { 0.0 } else { a.intersection(b).count() as f64 / all as f64 }
}

/// Neighbours of each node, both ways, links added up; a link to itself is kept once.
fn both_ways(n: usize, links: &[Link]) -> Vec<BTreeMap<usize, f64>> {
    let mut g = vec![BTreeMap::new(); n];
    for &(a, b, w) in links {
        *g[a].entry(b).or_insert(0.0) += w;
        if a != b {
            *g[b].entry(a).or_insert(0.0) += w;
        }
    }
    g
}

pub fn modularity(n: usize, links: &[Link], group: &[usize]) -> f64 {
    let m: f64 = links.iter().map(|l| l.2).sum();
    let k = group.iter().max().map_or(0, |v| v + 1);
    let (mut inside, mut ends) = (vec![0.0; k], vec![0.0; k]);
    for &(a, b, w) in links {
        ends[group[a]] += w;
        ends[group[b]] += w;
        if group[a] == group[b] {
            inside[group[a]] += w;
        }
    }
    debug_assert_eq!(group.len(), n);
    inside.iter().zip(&ends).map(|(l, d)| l / m - (d / (2.0 * m)).powi(2)).sum()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Groups {
    /// Group of each node, numbered by size: 0 is the largest.
    pub group: Vec<usize>,
    pub count: usize,
    pub modularity: f64,
}

/// One pass of Louvain from a random order; the best of `starts`. The same network and seed give the same groups.
pub fn louvain(n: usize, links: &[Link], starts: usize, seed: u64) -> Result<Groups, String> {
    check(n, links)?;
    if links.is_empty() {
        return Ok(Groups { group: (0..n).collect(), count: n, modularity: 0.0 });
    }
    let mut g = StdRng::seed_from_u64(seed);
    let (mut best, mut q) = (Vec::new(), f64::NEG_INFINITY);
    for _ in 0..starts.clamp(1, 200) {
        let group = one_start(n, links, &mut g);
        let v = modularity(n, links, &group);
        if v > q + 1e-12 {
            (best, q) = (group, v);
        }
    }
    let mut size: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for (i, c) in best.iter().enumerate() {
        let e = size.entry(*c).or_insert((0, i));
        e.0 += 1;
    }
    let mut order: Vec<(usize, (usize, usize))> = size.into_iter().collect();
    order.sort_by_key(|(_, (s, first))| (std::cmp::Reverse(*s), *first));
    let rename: BTreeMap<usize, usize> = order.iter().enumerate().map(|(i, (c, _))| (*c, i)).collect();
    Ok(Groups { count: order.len(), group: best.iter().map(|c| rename[c]).collect(), modularity: q })
}

fn one_start(n: usize, links: &[Link], g: &mut StdRng) -> Vec<usize> {
    let mut of: Vec<usize> = (0..n).collect(); // group of each first node
    let mut level: Vec<Link> = links.to_vec();
    let mut size = n;
    for _ in 0..50 {
        let near = both_ways(size, &level);
        // A link inside a merged node counts at both of its ends.
        let degree: Vec<f64> = near.iter().enumerate().map(|(i, v)| v.iter().map(|(j, w)| if i == *j { 2.0 * w } else { *w }).sum()).collect();
        let m2: f64 = degree.iter().sum();
        let mut group: Vec<usize> = (0..size).collect();
        let mut total = degree.clone();
        let mut order: Vec<usize> = (0..size).collect();
        order.shuffle(g);
        let mut moved_ever = false;
        for _ in 0..1_000 {
            let mut moved = false;
            for &i in &order {
                let mut to: BTreeMap<usize, f64> = BTreeMap::new();
                near[i].iter().filter(|(j, _)| **j != i).for_each(|(j, w)| *to.entry(group[*j]).or_insert(0.0) += w);
                let was = group[i];
                total[was] -= degree[i];
                let gain = |c: usize| to.get(&c).copied().unwrap_or(0.0) - total[c] * degree[i] / m2;
                let (mut at, mut top) = (was, gain(was));
                for c in to.keys() {
                    if gain(*c) > top + 1e-12 {
                        (at, top) = (*c, gain(*c));
                    }
                }
                total[at] += degree[i];
                group[i] = at;
                moved |= at != was;
            }
            moved_ever |= moved;
            if !moved {
                break;
            }
        }
        if !moved_ever {
            break;
        }
        let names: BTreeMap<usize, usize> = group.iter().collect::<BTreeSet<_>>().into_iter().enumerate().map(|(i, c)| (*c, i)).collect();
        of.iter_mut().for_each(|c| *c = names[&group[*c]]);
        let mut merged: BTreeMap<(usize, usize), f64> = BTreeMap::new();
        for &(a, b, w) in &level {
            let (x, y) = (names[&group[a]], names[&group[b]]);
            *merged.entry((x.min(y), x.max(y))).or_insert(0.0) += w;
        }
        size = names.len();
        level = merged.into_iter().map(|((a, b), w)| (a, b, w)).collect();
    }
    of
}

/// Share of a walk along the links, from→to, that is at each node; adds up to 1. A node without a way out sends the walk anywhere.
pub fn pagerank(n: usize, links: &[Link], damping: f64) -> Result<Vec<f64>, String> {
    check(n, links)?;
    if !(0.0..1.0).contains(&damping) {
        return Err("damping lies between 0 and 1".into());
    }
    let mut out = vec![0.0; n];
    links.iter().for_each(|(a, _, w)| out[*a] += w);
    let mut r = vec![1.0 / n as f64; n];
    for _ in 0..1_000 {
        let lost: f64 = (0..n).filter(|i| out[*i] == 0.0).map(|i| r[i]).sum();
        let mut next = vec![(1.0 - damping + damping * lost) / n as f64; n];
        links.iter().for_each(|(a, b, w)| next[*b] += damping * r[*a] * w / out[*a]);
        let s: f64 = next.iter().sum();
        next.iter_mut().for_each(|v| *v /= s);
        let change: f64 = next.iter().zip(&r).map(|(a, b)| (a - b).abs()).sum();
        r = next;
        if change < 1e-13 {
            return Ok(r);
        }
    }
    Err("the walk did not settle in 1,000 steps".into())
}

/// Loss of each node after `shock` has spread. `links` (a, b, w): a loses w for each 1 that b loses; scaled down where a
/// node's links add up to more than 1.
pub fn spread(n: usize, links: &[Link], shock: &[f64], phi: f64) -> Result<Vec<f64>, String> {
    check(n, links)?;
    if shock.len() != n || shock.iter().any(|v| !v.is_finite()) || !(0.0..1.0).contains(&phi) {
        return Err("one shock for each node, and a share passed on below 1, are needed".into());
    }
    let mut row = vec![0.0; n];
    links.iter().for_each(|(a, _, w)| row[*a] += w);
    let size = shock.iter().fold(0.0f64, |a, b| a.max(b.abs()));
    let mut x = shock.to_vec();
    for _ in 0..100_000 {
        let mut next = shock.to_vec();
        links.iter().for_each(|(a, b, w)| next[*a] += phi * w / row[*a].max(1.0) * x[*b]);
        let change = next.iter().zip(&x).fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
        x = next;
        // What is still to come is at most change·φ/(1 − φ).
        if change * phi / (1.0 - phi) <= 1e-12 * size {
            return Ok(x);
        }
    }
    Err("the shock did not settle".into())
}

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub names: Vec<String>,
    pub links: Vec<Link>,
    /// Share of the book's risk in each name; names that are not held have 0.
    pub risk: Vec<f64>,
    #[serde(default)]
    pub shock: Option<Vec<f64>>,
    #[serde(default = "half")]
    pub passed_on: f64,
    #[serde(default = "twenty")]
    pub starts: usize,
    #[serde(default)]
    pub seed: u64,
}

fn half() -> f64 { 0.5 }
fn twenty() -> usize { 20 }

#[derive(Debug, Clone, Serialize)]
pub struct Answer {
    pub groups: Groups,
    pub importance: Vec<f64>,
    /// Group that carries the largest share of the book's risk, that share, and the names held in it.
    pub largest: Option<(usize, f64, Vec<String>)>,
    pub held: usize,
    pub loss: Option<Vec<f64>>,
}

pub fn concentration(r: &Request) -> Result<Answer, String> {
    let n = r.names.len();
    if r.risk.len() != n || r.risk.iter().any(|v| !v.is_finite()) {
        return Err("one share of risk for each name is needed".into());
    }
    let groups = louvain(n, &r.links, r.starts, r.seed)?;
    let back: Vec<Link> = r.links.iter().flat_map(|&(a, b, w)| [(a, b, w), (b, a, w)]).collect();
    let importance = pagerank(n, &back, 0.85)?;
    let mut share = vec![0.0; groups.count];
    r.risk.iter().zip(&groups.group).for_each(|(v, c)| share[*c] += v);
    let held = r.risk.iter().filter(|v| **v != 0.0).count();
    let top = (0..groups.count).fold(None, |a: Option<usize>, c| if a.is_none_or(|a| share[c] > share[a]) { Some(c) } else { a });
    let largest = top.filter(|_| held > 0).map(|c| (c, share[c], (0..n).filter(|i| groups.group[*i] == c && r.risk[*i] != 0.0).map(|i| r.names[i].clone()).collect()));
    let loss = r.shock.as_ref().map(|s| spread(n, &r.links, s, r.passed_on)).transpose()?;
    Ok(Answer { groups, importance, largest, held, loss })
}

/// {"net": Net, "weeks": [Picture]} → one forecast for each node
#[pyfunction]
pub fn graph_net_json(py: Python<'_>, request: &str) -> PyResult<Vec<f64>> {
    #[derive(Deserialize)]
    struct Req {
        net: net::Net,
        weeks: Vec<net::Picture>,
    }
    let r: Req = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid network: {e}")))?;
    py.allow_threads(|| r.net.forecast(&r.weeks)).map_err(PyValueError::new_err)
}

/// Groups, importance, the group that carries most of the book's risk, and the spread of a shock. JSON in, JSON out.
#[pyfunction]
pub fn graph_concentration_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: Request = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid network: {e}")))?;
    let a = py.allow_threads(|| concentration(&r)).map_err(PyValueError::new_err)?;
    serde_json::to_string(&a).map_err(|e| PyValueError::new_err(format!("cannot serialise result: {e}")))
}

/// Weighted mean of a figure over the neighbours of each node.
#[pyfunction]
pub fn graph_neighbours(links: Vec<Link>, value: Vec<Option<f64>>) -> PyResult<Vec<Option<f64>>> {
    features::neighbours(value.len(), &links, &value).map_err(PyValueError::new_err)
}

/// As many links from each node, to nodes drawn at random: the control without which no neighbour is believed.
#[pyfunction]
pub fn graph_random_links(nodes: usize, links: Vec<Link>, seed: u64) -> PyResult<Vec<Link>> {
    features::random_links(nodes, &links, seed).map_err(PyValueError::new_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpha::ols::inverse;

    /// Zachary's karate club (1977): 34 members, 78 friendships.
    pub const CLUB: [(usize, usize); 78] = [
        (0, 1), (0, 2), (0, 3), (0, 4), (0, 5), (0, 6), (0, 7), (0, 8), (0, 10), (0, 11), (0, 12), (0, 13), (0, 17), (0, 19), (0, 21), (0, 31), (1, 2), (1, 3), (1, 7), (1, 13),
        (1, 17), (1, 19), (1, 21), (1, 30), (2, 3), (2, 7), (2, 8), (2, 9), (2, 13), (2, 27), (2, 28), (2, 32), (3, 7), (3, 12), (3, 13), (4, 6), (4, 10), (5, 6), (5, 10), (5, 16),
        (6, 16), (8, 30), (8, 32), (8, 33), (9, 33), (13, 33), (14, 32), (14, 33), (15, 32), (15, 33), (18, 32), (18, 33), (19, 33), (20, 32), (20, 33), (22, 32), (22, 33), (23, 25),
        (23, 27), (23, 29), (23, 32), (23, 33), (24, 25), (24, 27), (24, 31), (25, 31), (26, 29), (26, 33), (27, 33), (28, 31), (28, 33), (29, 32), (29, 33), (30, 32), (30, 33),
        (31, 32), (31, 33), (32, 33)];

    fn club() -> Vec<Link> { CLUB.iter().map(|(a, b)| (*a, *b, 1.0)).collect() }

    #[test]
    fn zacharys_club_falls_into_four_groups() {
        let g = louvain(34, &club(), 20, 0).unwrap();
        // The known optimum (Brandes et al. 2008): 0.4198 with four groups.
        assert!(g.count == 4 && (g.modularity - 0.41978961209730).abs() < 1e-10, "{g:?}");
        assert_eq!(g, louvain(34, &club(), 20, 0).unwrap());
        // The split that Zachary saw has a modularity of .3715 (Newman & Girvan 2004, .3582 with the book's weights left out).
        let one: Vec<usize> = vec![0; 34];
        assert!(modularity(34, &club(), &one).abs() < 1e-12);
    }

    #[test]
    fn two_recipes_share_two_of_seven() {
        let s = |v: &[usize]| v.iter().copied().collect::<BTreeSet<_>>();
        assert!((jaccard(&s(&[1, 2, 3, 4]), &s(&[3, 4, 5, 6, 7])) - 2.0 / 7.0).abs() < 1e-15 && jaccard(&s(&[]), &s(&[])) == 0.0);
    }

    #[test]
    fn importance_adds_up_to_one_and_meets_a_known_case() {
        let back: Vec<Link> = club().iter().flat_map(|&(a, b, w)| [(a, b, w), (b, a, w)]).collect();
        let r = pagerank(34, &back, 0.85).unwrap();
        assert!((r.iter().sum::<f64>() - 1.0).abs() < 1e-12 && r[33] > r[0] && r[0] > r[2]);
        // Two nodes, a → b, b without a way out: b = (1 + d)/(2 + d).
        let r = pagerank(2, &[(0, 1, 1.0)], 0.85).unwrap();
        assert!((r[1] - 1.85 / 2.85).abs() < 1e-12);
    }

    #[test]
    fn a_shock_ends_where_the_matrix_says() {
        let links = vec![(0, 1, 0.5), (1, 2, 0.3), (2, 0, 0.9), (2, 1, 0.6), (3, 2, 0.2)]; // row 2 adds up to 1.5
        let (s, phi) = ([1.0, 0.0, 0.5, 0.0], 0.8);
        let x = spread(4, &links, &s, phi).unwrap();
        let mut m: Vec<Vec<f64>> = (0..4).map(|i| (0..4).map(|j| f64::from(u8::from(i == j))).collect()).collect();
        for (a, b, w) in &links {
            m[*a][*b] -= phi * w / if *a == 2 { 1.5 } else { 1.0 };
        }
        let inv = inverse(&m).unwrap();
        for i in 0..4 {
            assert!((x[i] - inv[i].iter().zip(&s).map(|(a, b)| a * b).sum::<f64>()).abs() < 1e-10);
        }
        assert!(spread(4, &links, &s, 1.0).is_err() && spread(4, &[(0, 9, 1.0)], &s, 0.5).is_err());
    }

    #[test]
    fn a_book_that_is_one_bet_is_named() {
        // Two triangles joined by one link; the book holds the first triangle and one name of the second.
        let links = vec![(0, 1, 1.0), (1, 2, 1.0), (0, 2, 1.0), (3, 4, 1.0), (4, 5, 1.0), (3, 5, 1.0), (2, 3, 0.1)];
        let names: Vec<String> = "ABCDEF".chars().map(String::from).collect();
        let a = concentration(&Request { names, links, risk: vec![0.3, 0.3, 0.2, 0.2, 0.0, 0.0], shock: None, passed_on: 0.5, starts: 20, seed: 0 }).unwrap();
        let (_, share, held) = a.largest.unwrap();
        assert!((share - 0.8).abs() < 1e-12 && held == ["A", "B", "C"] && a.held == 4 && a.groups.count == 2);
    }
}
