//! librosa.sequence.viterbi_binary, as inaVAMOS calls it (`viterbi_binary(prob[None, :], [[t, 1 - t],
//! [1 - t, t]])`): one binary state, uniform marginal and initial distributions, in float64 like
//! librosa, ties going to the inactive state as numpy's argmax takes the first.

/// The most likely active/inactive path for frame probabilities of activity, under a symmetric
/// transition matrix with self-transition probability `transition`.
pub fn viterbi_binary(prob: &[f32], transition: f64) -> Vec<bool> {
    let n = prob.len();
    if n == 0 {
        return Vec::new();
    }
    // numpy's finfo(float64).tiny, added before every log so a zero stays finite
    let tiny = f64::MIN_POSITIVE;
    let trans = [
        [transition, 1.0 - transition],
        [1.0 - transition, transition],
    ];
    let log_trans = trans.map(|row| row.map(|p| (p + tiny).ln()));
    let log_half = (0.5 + tiny).ln();
    // prob_binary rows: 1 - p is taken in float32 (prob's dtype) before it becomes float64
    let log_prob = |t: usize, s: usize| {
        let p = if s == 1 {
            f64::from(prob[t])
        } else {
            f64::from(1.0f32 - prob[t])
        };
        (p + tiny).ln() - log_half
    };
    let mut value = vec![[0.0f64; 2]; n];
    let mut ptr = vec![[0u8; 2]; n];
    value[0] = [log_prob(0, 0) + log_half, log_prob(0, 1) + log_half];
    for t in 1..n {
        for j in 0..2 {
            let from0 = value[t - 1][0] + log_trans[0][j];
            let from1 = value[t - 1][1] + log_trans[1][j];
            let (k, best) = if from1 > from0 {
                (1, from1)
            } else {
                (0, from0)
            };
            ptr[t][j] = k;
            value[t][j] = log_prob(t, j) + best;
        }
    }
    let mut state = vec![false; n];
    let mut s = usize::from(value[n - 1][1] > value[n - 1][0]);
    state[n - 1] = s == 1;
    for t in (0..n - 1).rev() {
        s = usize::from(ptr[t + 1][s]);
        state[t] = s == 1;
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_blips_are_smoothed_away() {
        let p = [0.1, 0.7, 0.4, 0.3, 0.8, 0.9, 0.8, 0.2, 0.6, 0.3];
        let path =
            |t: f64| -> Vec<u8> { viterbi_binary(&p, t).iter().map(|&b| u8::from(b)).collect() };
        // librosa.sequence.viterbi_binary's answers for librosa's example probabilities
        assert_eq!(path(0.9), vec![0, 0, 0, 0, 1, 1, 1, 1, 1, 1]);
        assert_eq!(path(0.6), vec![0, 1, 0, 0, 1, 1, 1, 0, 0, 0]);
        assert_eq!(path(0.99), vec![1; 10]);
        assert!(viterbi_binary(&[], 0.99).is_empty());
        assert_eq!(viterbi_binary(&[0.5, 0.5], 0.99), vec![false, false]);
    }
}
