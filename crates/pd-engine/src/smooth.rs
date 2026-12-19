//! Parametri "smussati" (smoothing).
//!
//! Se un volume salta da 1.0 a 0.0 da un campione all'altro, la forma d'onda
//! ha un gradino verticale: all'orecchio è un "click". Per evitarlo ogni
//! parametro audio non salta al nuovo valore ma ci arriva con una rampa
//! lineare di qualche millisecondo. 5 ms bastano a togliere il click e sono
//! troppo brevi per essere percepiti come ritardo.

#[derive(Debug, Clone)]
pub struct Smoothed {
    current: f32,
    target: f32,
    step: f32,
    /// Campioni rimanenti prima di arrivare al target.
    remaining: u32,
    ramp_len: u32,
}

impl Smoothed {
    /// `ramp_len`: durata della rampa in frame (es. 5 ms a 48 kHz = 240).
    pub fn new(value: f32, ramp_len: u32) -> Self {
        Self { current: value, target: value, step: 0.0, remaining: 0, ramp_len: ramp_len.max(1) }
    }

    pub fn set_target(&mut self, target: f32) {
        if target == self.target {
            return;
        }
        self.target = target;
        self.remaining = self.ramp_len;
        self.step = (target - self.current) / self.ramp_len as f32;
    }

    /// Salta subito al valore, senza rampa (usato solo a deck fermo/muto).
    pub fn reset(&mut self, value: f32) {
        self.current = value;
        self.target = value;
        self.remaining = 0;
    }

    /// Valore per il prossimo frame.
    #[inline]
    pub fn next_value(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current = if self.remaining == 0 { self.target } else { self.current + self.step };
        }
        self.current
    }

    #[inline]
    pub fn current(&self) -> f32 {
        self.current
    }
    #[inline]
    pub fn target(&self) -> f32 {
        self.target
    }
    #[inline]
    pub fn is_settled(&self) -> bool {
        self.remaining == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rampa_lineare_arriva_esattamente_al_target() {
        let mut s = Smoothed::new(0.0, 4);
        s.set_target(1.0);
        let v: Vec<f32> = (0..6).map(|_| s.next_value()).collect();
        assert_eq!(v, vec![0.25, 0.5, 0.75, 1.0, 1.0, 1.0]);
        assert!(s.is_settled());
    }

    #[test]
    fn nessun_salto_maggiore_del_passo() {
        let mut s = Smoothed::new(1.0, 240);
        s.set_target(0.0);
        let mut prev = 1.0;
        for _ in 0..300 {
            let x = s.next_value();
            assert!((prev - x).abs() <= 1.0 / 240.0 + 1e-6);
            prev = x;
        }
        assert_eq!(prev, 0.0);
    }
}
