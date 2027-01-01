"""
Hierarchical Risk Parity — M7 L4: clustering → quasi-diagonalization → recursive bisection
"""

import numpy as np
from typing import List, Tuple
from scipy.cluster.hierarchy import linkage, leaves_list
from scipy.spatial.distance import squareform


def correlation_distance(corr: np.ndarray) -> np.ndarray:
    """d(ρ_ij) = √(2(1-ρ_ij))"""
    return np.sqrt(np.maximum(2 * (1 - np.clip(corr, -1, 1)), 0))


def _cluster_var(cov: np.ndarray) -> float:
    """Variance of a cluster held at its own inverse-variance weights (López de Prado 2016)."""
    w = 1 / np.diag(cov)
    w = w / w.sum()
    return float(w @ cov @ w)


def get_rec_bipart(cov: np.ndarray, n: int) -> np.ndarray:
    """Recursive bisection in quasi-diagonal order: each half gets α = 1 − V₁/(V₁ + V₂) of its parent's weight."""
    w = np.ones(n)
    parts = [(0, n)]
    while parts:
        start, end = parts.pop()
        if end - start < 2:
            continue
        mid = (start + end) // 2
        v0, v1 = _cluster_var(cov[start:mid, start:mid]), _cluster_var(cov[mid:end, mid:end])
        alpha = 1 - v0 / (v0 + v1)
        w[start:mid] *= alpha
        w[mid:end] *= 1 - alpha
        parts += [(start, mid), (mid, end)]
    return w / w.sum()


def hrp_weights(cov: np.ndarray) -> Tuple[np.ndarray, np.ndarray, List]:
    """
    Full HRP: correlation distance → linkage → quasi-diag → recursive bisection.
    Returns (weights, sort_order, dendrogram_linkage).
    """
    n = cov.shape[0]
    if n == 1:
        return np.array([1.0]), np.array([0]), []

    # Correlation matrix
    vol = np.sqrt(np.diag(cov))
    if not (vol > 0).all():
        raise ValueError("every asset needs a variance above 0")
    corr = cov / np.outer(vol, vol)
    dist = correlation_distance(corr)
    np.fill_diagonal(dist, 0)

    # Hierarchical clustering (single linkage)
    cond_dist = squareform(dist, checks=False)
    link = linkage(cond_dist, method="single")

    # Quasi-diagonal order (leaf order from dendrogram)
    sort_ix = leaves_list(link)
    if len(sort_ix) < n:
        sort_ix = np.concatenate([sort_ix, np.setdiff1d(np.arange(n), sort_ix)])

    # Reorder cov for recursive bisection
    cov_sorted = cov[np.ix_(sort_ix, sort_ix)]
    w_sorted = get_rec_bipart(cov_sorted, n)

    # Map back to original asset order
    w_orig = np.zeros(n)
    for i, idx in enumerate(sort_ix):
        w_orig[idx] = w_sorted[i]

    w_orig = w_orig / w_orig.sum()
    return w_orig, sort_ix, link.tolist()
