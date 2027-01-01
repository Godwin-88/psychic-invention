//! Neighbours as an ordinary input (GraphAlpha plan GDR5): for each figure of a name also its weighted mean over the names
//! linked to it, one column for each kind of link. Never shown without two controls: random links with the same number for
//! each name, and the links as they stood at the start.

use super::Link;
use rand::{rngs::StdRng, seq::index::sample, SeedableRng};

/// Weighted mean of `value` over the nodes that each node points to; none without a known neighbour.
pub fn neighbours(n: usize, links: &[Link], value: &[Option<f64>]) -> Result<Vec<Option<f64>>, String> {
    super::check(n, links)?;
    if value.len() != n || value.iter().flatten().any(|v| !v.is_finite()) {
        return Err("one finite value, or none, for each node is needed".into());
    }
    let mut s = vec![(0.0, 0.0); n];
    for &(a, b, w) in links.iter().filter(|(a, b, _)| a != b) {
        if let Some(v) = value[b] {
            s[a].0 += w * v;
            s[a].1 += w;
        }
    }
    Ok(s.into_iter().map(|(v, w)| (w > 0.0).then(|| v / w)).collect())
}

/// The same number of links from each node, with the same strengths, to nodes drawn at random.
pub fn random_links(n: usize, links: &[Link], seed: u64) -> Result<Vec<Link>, String> {
    super::check(n, links)?;
    let mut g = StdRng::seed_from_u64(seed);
    let mut by: Vec<Vec<f64>> = vec![Vec::new(); n];
    links.iter().filter(|(a, b, _)| a != b).for_each(|(a, _, w)| by[*a].push(*w));
    let mut out = Vec::with_capacity(links.len());
    for (a, w) in by.iter().enumerate() {
        if w.len() > n - 1 {
            return Err("a node has more links than there are other nodes".into());
        }
        for (b, w) in sample(&mut g, n - 1, w.len()).into_iter().zip(w) {
            out.push((a, if b >= a { b + 1 } else { b }, *w)); // never itself
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpha::ols;
    use rand_distr::{Distribution, StandardNormal};

    #[test]
    fn a_mean_over_neighbours_and_an_unknown_one() {
        let links = [(0, 1, 1.0), (0, 2, 3.0), (1, 2, 1.0), (2, 2, 9.0)];
        let v = neighbours(3, &links, &[Some(5.0), Some(1.0), Some(2.0)]).unwrap();
        assert_eq!(v, [Some(1.75), Some(2.0), None]);
        assert_eq!(neighbours(3, &links, &[None, None, Some(2.0)]).unwrap()[0], Some(2.0));
    }

    #[test]
    fn a_planted_effect_is_found_with_true_links_only() {
        // Plan 28.4: where the average of the neighbours matters, true links explain it and random ones do not.
        let (n, t) = (52, 400);
        let mut g = StdRng::seed_from_u64(1);
        let links: Vec<Link> = (0..n).flat_map(|a| (1..=6).map(move |k| (a, (a + k * k) % n, 1.0))).collect();
        let fake = random_links(n, &links, 3).unwrap();
        assert!(fake.len() == links.len() && fake.iter().all(|(a, b, _)| a != b) && (0..n).all(|i| fake.iter().filter(|l| l.0 == i).count() == 6));
        let (mut own, mut with, mut random, mut y) = (vec![], vec![], vec![], vec![]);
        for _ in 0..t {
            let x: Vec<Option<f64>> = (0..n).map(|_| Some(StandardNormal.sample(&mut g))).collect();
            let (a, b) = (neighbours(n, &links, &x).unwrap(), neighbours(n, &fake, &x).unwrap());
            for i in 0..n {
                let e: f64 = StandardNormal.sample(&mut g);
                y.push(0.4 * x[i].unwrap() + 0.8 * a[i].unwrap() + e);
                own.push(vec![1.0, x[i].unwrap()]);
                with.push(vec![1.0, x[i].unwrap(), a[i].unwrap()]);
                random.push(vec![1.0, x[i].unwrap(), b[i].unwrap()]);
            }
        }
        let left = |x: &[Vec<f64>]| { let w = ols::fit(x, &y).unwrap(); x.iter().zip(&y).map(|(r, y)| (y - ols::predict(r, &w)).powi(2)).sum::<f64>() };
        let (a, b, c) = (left(&own), left(&with), left(&random));
        // Planted: .64/6 = .107 of variance on top of 1; random links give back a few hundredths of it at most.
        assert!((a - b) / a > 0.07 && (a - c) / a < 0.02, "{} {}", (a - b) / a, (a - c) / a);
    }
}
