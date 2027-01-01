//! Forecast of a small graph network with a memory (GraphAlpha plan GDR6). It is trained elsewhere (PyTorch, `research/graph_net`);
//! here its exported weights are calculated, so that a decision can be replayed with no other library.
//!
//! One relational layer (Schlichtkrull et al. 2018; GraphSAGE, Hamilton et al. 2017), for the links of each type t:
//!   h_v' = ReLU(W₁·h_v + Σ_t W_t·Σ_u a_uv·h_u + b),  a_uv = the link's weight over the sum of the weights into v.
//! Two layers let news travel two links. Over up to 12 weekly pictures a gated recurrent unit (Cho et al. 2014, in PyTorch's form)
//! gives a memory:
//!   r = σ(W_r x + b_r + U_r h + c_r), z = σ(W_z x + b_z + U_z h + c_z), n = tanh(W_n x + b_n + r ⊙ (U_n h + c_n)), h' = (1 − z) ⊙ n + z ⊙ h.
//! The forecast is a linear function of the last h. Inputs are first standardised with the numbers of the training years.

use super::Link;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const HIDDEN: usize = 16;
pub const PARAMETERS: usize = 5_000;
pub const WEEKS: usize = 12;

type Matrix = Vec<Vec<f64>>; // rows are outputs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layer {
    pub own: Matrix,
    pub links: BTreeMap<String, Matrix>,
    pub bias: Vec<f64>,
}

/// Each matrix has the rows of r, z and n below one another, as in PyTorch (`weight_ih_l0`, `weight_hh_l0`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Memory {
    pub input: Matrix,
    pub state: Matrix,
    pub input_bias: Vec<f64>,
    pub state_bias: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Net {
    pub mean: Vec<f64>,
    pub sd: Vec<f64>,
    pub layers: Vec<Layer>,
    pub memory: Option<Memory>,
    pub out: Vec<f64>,
    pub out_bias: f64,
}

/// One week: inputs of every node, and links (to, from, weight) by type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Picture {
    pub inputs: Matrix,
    pub links: BTreeMap<String, Vec<Link>>,
}

fn times(m: &Matrix, x: &[f64], add: &mut [f64]) {
    m.iter().zip(add).for_each(|(row, y)| *y += row.iter().zip(x).map(|(a, b)| a * b).sum::<f64>());
}

fn shape(m: &Matrix, rows: usize, cols: usize) -> bool {
    m.len() == rows && m.iter().all(|r| r.len() == cols && r.iter().all(|x| x.is_finite()))
}

impl Net {
    pub fn parameters(&self) -> usize {
        let m = |x: &Matrix| x.iter().map(Vec::len).sum::<usize>();
        self.layers.iter().map(|l| m(&l.own) + l.links.values().map(m).sum::<usize>() + l.bias.len()).sum::<usize>()
            + self.memory.as_ref().map_or(0, |g| m(&g.input) + m(&g.state) + g.input_bias.len() + g.state_bias.len())
            + self.out.len() + 1
    }

    pub fn check(&self) -> Result<(), String> {
        let good = |v: &[f64]| v.iter().all(|x| x.is_finite());
        let mut width = self.mean.len();
        let mut ok = width > 0 && self.sd.len() == width && good(&self.mean) && good(&self.sd) && self.sd.iter().all(|x| *x > 0.0) && (1..=2).contains(&self.layers.len());
        for l in &self.layers {
            let h = l.own.len();
            ok &= (1..=HIDDEN).contains(&h) && shape(&l.own, h, width) && l.links.values().all(|m| shape(m, h, width)) && l.bias.len() == h && good(&l.bias);
            width = h;
        }
        if let Some(g) = &self.memory {
            let h = g.state.len() / 3;
            ok &= (1..=HIDDEN).contains(&h) && shape(&g.input, 3 * h, width) && shape(&g.state, 3 * h, h) && g.input_bias.len() == 3 * h && g.state_bias.len() == 3 * h && good(&g.input_bias) && good(&g.state_bias);
            width = h;
        }
        ok &= self.out.len() == width && good(&self.out) && self.out_bias.is_finite();
        if !ok {
            return Err("the weights do not fit together, or one is no number".into());
        }
        if self.parameters() > PARAMETERS {
            return Err(format!("{} weights; at most {PARAMETERS} are allowed", self.parameters()));
        }
        Ok(())
    }

    fn picture(&self, p: &Picture) -> Result<Matrix, String> {
        let n = p.inputs.len();
        if n == 0 || p.inputs.iter().any(|r| r.len() != self.mean.len() || r.iter().any(|x| !x.is_finite())) {
            return Err("every node needs all its inputs".into());
        }
        let mut h: Matrix = p.inputs.iter().map(|r| r.iter().zip(self.mean.iter().zip(&self.sd)).map(|(x, (m, s))| (x - m) / s).collect()).collect();
        for links in p.links.values() {
            if links.iter().any(|(to, from, w)| *to >= n || *from >= n || !(w.is_finite() && *w > 0.0)) {
                return Err("a link names a node that is not there, or has no strength above zero".into());
            }
        }
        for l in &self.layers {
            let mut next: Matrix = h.iter().map(|x| { let mut y = l.bias.clone(); times(&l.own, x, &mut y); y }).collect();
            for (kind, m) in &l.links {
                let Some(links) = p.links.get(kind) else { continue };
                let (mut sum, mut total) = (vec![vec![0.0; h[0].len()]; n], vec![0.0; n]);
                for (to, from, w) in links {
                    total[*to] += w;
                    sum[*to].iter_mut().zip(&h[*from]).for_each(|(s, x)| *s += w * x);
                }
                for v in 0..n {
                    if total[v] > 0.0 {
                        sum[v].iter_mut().for_each(|s| *s /= total[v]);
                        times(m, &sum[v], &mut next[v]);
                    }
                }
            }
            next.iter_mut().flatten().for_each(|x| *x = x.max(0.0));
            h = next;
        }
        Ok(h)
    }

    /// One forecast for each node, from the oldest picture to the newest. Without a memory only the newest is used.
    pub fn forecast(&self, weeks: &[Picture]) -> Result<Vec<f64>, String> {
        self.check()?;
        if weeks.is_empty() || weeks.len() > WEEKS || weeks.iter().any(|w| w.inputs.len() != weeks[0].inputs.len()) {
            return Err(format!("1 to {WEEKS} weekly pictures of the same nodes are needed"));
        }
        let h = match &self.memory {
            None => self.picture(&weeks[weeks.len() - 1])?,
            Some(g) => {
                let k = g.state.len() / 3;
                let sigma = |x: f64| 1.0 / (1.0 + (-x).exp());
                let mut h = vec![vec![0.0; k]; weeks[0].inputs.len()];
                for w in weeks {
                    for (x, s) in self.picture(w)?.iter().zip(h.iter_mut()) {
                        let (mut a, mut b) = (g.input_bias.clone(), g.state_bias.clone());
                        times(&g.input, x, &mut a);
                        times(&g.state, s, &mut b);
                        for i in 0..k {
                            let (r, z) = (sigma(a[i] + b[i]), sigma(a[k + i] + b[k + i]));
                            s[i] = (1.0 - z) * (a[2 * k + i] + r * b[2 * k + i]).tanh() + z * s[i];
                        }
                    }
                }
                h
            }
        };
        Ok(h.iter().map(|x| self.out_bias + x.iter().zip(&self.out).map(|(a, b)| a * b).sum::<f64>()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(own: f64, near: f64) -> Net {
        Net {
            mean: vec![0.0], sd: vec![1.0],
            layers: vec![Layer { own: vec![vec![own]], links: BTreeMap::from([("s".into(), vec![vec![near]])]), bias: vec![0.0] }],
            memory: None, out: vec![1.0], out_bias: 0.0,
        }
    }
    fn chain() -> Picture {
        // 0 hears 1, 1 hears 2 (three times as strongly as 0)
        Picture { inputs: vec![vec![1.0], vec![2.0], vec![4.0]], links: BTreeMap::from([("s".into(), vec![(0, 1, 1.0), (1, 2, 3.0), (1, 0, 1.0)])]) }
    }

    #[test]
    fn by_hand() {
        // 1 + .5·2; 2 + .5·(3·4 + 1·1)/4; 4 + nothing
        assert_eq!(one(1.0, 0.5).forecast(&[chain()]).unwrap(), vec![2.0, 3.625, 4.0]);
        // Two layers: news from 2 reaches 0.
        let mut two = one(0.0, 1.0);
        two.layers.push(two.layers[0].clone());
        assert_eq!(two.forecast(&[chain()]).unwrap()[0], 3.25);
        // ReLU: below zero nothing passes.
        assert_eq!(one(-1.0, 0.0).forecast(&[chain()]).unwrap(), vec![0.0; 3]);
    }

    #[test]
    fn a_memory_that_keeps_everything_and_one_that_keeps_nothing() {
        let memory = |keep: f64| Memory { input: vec![vec![0.0], vec![0.0], vec![1.0]], state: vec![vec![0.0]; 3], input_bias: vec![0.0, keep, 0.0], state_bias: vec![0.0; 3] };
        let mut n = one(1.0, 0.0);
        n.memory = Some(memory(-50.0));
        let now = n.forecast(&[chain(), chain()]).unwrap();
        assert!((now[0] - 1f64.tanh()).abs() < 1e-12);
        n.memory = Some(memory(50.0));
        assert!(n.forecast(&[chain(), chain()]).unwrap()[0].abs() < 1e-12);
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        assert!(one(f64::NAN, 0.0).check().is_err());
        let mut n = one(1.0, 1.0);
        n.out = vec![1.0, 2.0];
        assert!(n.check().is_err());
        let wide = Net { mean: vec![0.0; 400], sd: vec![1.0; 400], layers: vec![Layer { own: vec![vec![0.0; 400]; 16], links: BTreeMap::new(), bias: vec![0.0; 16] }], memory: None, out: vec![0.0; 16], out_bias: 0.0 };
        assert!(wide.check().unwrap_err().contains("at most"));
        assert!(one(1.0, 1.0).forecast(&[]).is_err() && one(1.0, 1.0).forecast(&vec![chain(); 13]).is_err());
        let mut bad = chain();
        bad.links.get_mut("s").unwrap().push((9, 0, 1.0));
        assert!(one(1.0, 1.0).forecast(&[bad]).is_err());
    }
}
