//! Equalizador do usuário: bandas, pré-amplificação, liga/desliga e preset, aplicados aos
//! parâmetros de DSP lidos pela thread de áudio.
//!
//! No `state.json` o preset continua sendo um texto (`eq_preset`); a conversão para
//! [`EqPreset`] acontece só na leitura e na gravação ([`Equalizer::from_state`] / [`Equalizer::save_to`]).

use std::sync::Arc;

use crate::dsp::{DspParams, EQ_BANDS, EQ_PRESETS};
use crate::state::PersistedState;

/// Nome gravado quando as bandas foram ajustadas à mão.
pub const CUSTOM_NAME: &str = "Personalizado";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqPreset {
    /// Um dos [`EQ_PRESETS`].
    Named(&'static str),
    /// Bandas ajustadas à mão.
    Custom,
}

impl EqPreset {
    /// Preset com esse nome; nomes desconhecidos (ou "Personalizado") viram `Custom`.
    pub fn from_name(name: &str) -> Self {
        EQ_PRESETS.iter().find(|(n, _)| *n == name).map_or(EqPreset::Custom, |(n, _)| EqPreset::Named(n))
    }

    pub fn name(self) -> &'static str {
        match self {
            EqPreset::Named(n) => n,
            EqPreset::Custom => CUSTOM_NAME,
        }
    }

    fn gains(self) -> Option<&'static [f32; EQ_BANDS]> {
        match self {
            EqPreset::Named(n) => EQ_PRESETS.iter().find(|(p, _)| *p == n).map(|(_, g)| g),
            EqPreset::Custom => None,
        }
    }
}

/// Ajustes em meio dB (o passo dos sliders).
fn round_half(db: f32) -> f32 {
    (db * 2.0).round() / 2.0
}

pub struct Equalizer {
    params: Arc<DspParams>,
    enabled: bool,
    gains: [f32; EQ_BANDS],
    preamp: f32,
    preset: EqPreset,
}

impl Equalizer {
    /// Equalizador com os ajustes salvos, já aplicados a `params`.
    pub fn from_state(params: Arc<DspParams>, st: &PersistedState) -> Self {
        let eq = Self {
            params,
            enabled: st.eq_enabled,
            gains: st.eq_gains,
            preamp: st.eq_preamp,
            preset: EqPreset::from_name(&st.eq_preset),
        };
        eq.params.set_enabled(eq.enabled);
        eq.params.set_preamp(eq.preamp);
        for (i, g) in eq.gains.iter().enumerate() {
            eq.params.set_gain(i, *g);
        }
        eq
    }

    /// Copia os ajustes para o estado persistido (mesmos campos e formato de sempre).
    pub fn save_to(&self, st: &mut PersistedState) {
        st.eq_enabled = self.enabled;
        st.eq_gains = self.gains;
        st.eq_preamp = self.preamp;
        st.eq_preset = self.preset.name().to_string();
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn gain(&self, band: usize) -> f32 {
        self.gains.get(band).copied().unwrap_or(0.0)
    }

    pub fn preamp(&self) -> f32 {
        self.preamp
    }

    pub fn preset(&self) -> EqPreset {
        self.preset
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        self.params.set_enabled(on);
    }

    /// Ajusta uma banda (passo de 0,5 dB): o preset vira "Personalizado" e o equalizador liga.
    /// `false` se a banda não existe.
    pub fn set_band(&mut self, band: usize, db: f32) -> bool {
        if band >= EQ_BANDS {
            return false;
        }
        let db = round_half(db);
        self.gains[band] = db;
        self.params.set_gain(band, db);
        self.preset = EqPreset::Custom;
        if !self.enabled {
            self.set_enabled(true);
        }
        true
    }

    pub fn set_preamp(&mut self, db: f32) {
        let db = round_half(db);
        self.preamp = db;
        self.params.set_preamp(db);
    }

    /// Aplica um preset e liga o equalizador. A pré-amplificação compensa metade do maior
    /// reforço, para evitar clipping. `Custom` não muda nada.
    pub fn apply_preset(&mut self, preset: EqPreset) {
        let Some(gains) = preset.gains() else { return };
        for (i, g) in gains.iter().enumerate() {
            self.gains[i] = *g;
            self.params.set_gain(i, *g);
        }
        let max = gains.iter().copied().fold(0.0f32, f32::max);
        self.set_preamp(-(max * 0.5).round());
        self.preset = preset;
        self.set_enabled(true);
    }

    /// Botão "Zerar": preset Flat e pré-amplificação em 0 dB.
    pub fn reset(&mut self) {
        self.apply_preset(EqPreset::Named("Flat"));
        self.set_preamp(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq() -> (Equalizer, Arc<DspParams>) {
        let params = Arc::new(DspParams::new());
        (Equalizer::from_state(params.clone(), &PersistedState::default()), params)
    }

    #[test]
    fn preset_names_roundtrip() {
        assert_eq!(EqPreset::from_name("Rock"), EqPreset::Named("Rock"));
        assert_eq!(EqPreset::from_name("Rock").name(), "Rock");
        assert_eq!(EqPreset::from_name(CUSTOM_NAME), EqPreset::Custom);
        assert_eq!(EqPreset::from_name("não existe"), EqPreset::Custom);
        assert_eq!(EqPreset::Custom.name(), "Personalizado");
    }

    #[test]
    fn preset_sets_gains_preamp_and_enables() {
        let (mut eq, params) = eq();
        assert!(!eq.enabled());
        eq.apply_preset(EqPreset::from_name("Rock"));
        assert!(eq.enabled() && params.enabled());
        assert_eq!(eq.gain(0), 4.5);
        assert_eq!(params.gain(0), 4.5);
        // Maior reforço 4,5 dB → pré-amplificação −2 dB.
        assert_eq!(eq.preamp(), -2.0);
        assert_eq!(params.preamp(), -2.0);
        assert_eq!(eq.preset(), EqPreset::Named("Rock"));
    }

    #[test]
    fn manual_band_becomes_custom_and_enables() {
        let (mut eq, params) = eq();
        assert!(eq.set_band(3, 2.3));
        assert_eq!(eq.gain(3), 2.5, "passo de meio dB");
        assert_eq!(params.gain(3), 2.5);
        assert!(eq.enabled());
        assert_eq!(eq.preset(), EqPreset::Custom);
        assert!(!eq.set_band(EQ_BANDS, 1.0));
    }

    #[test]
    fn reset_zeroes_everything() {
        let (mut eq, _) = eq();
        eq.apply_preset(EqPreset::from_name("Bass Boost"));
        eq.set_preamp(-5.0);
        eq.reset();
        assert!((0..EQ_BANDS).all(|b| eq.gain(b) == 0.0));
        assert_eq!(eq.preamp(), 0.0);
        assert_eq!(eq.preset(), EqPreset::Named("Flat"));
    }

    #[test]
    fn state_keeps_preset_as_text() {
        let (mut eq, _) = eq();
        eq.set_band(0, 3.0);
        let mut st = PersistedState::default();
        eq.save_to(&mut st);
        assert_eq!(st.eq_preset, "Personalizado");
        assert_eq!(st.eq_gains[0], 3.0);
        assert!(st.eq_enabled);
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["eq_preset"], "Personalizado");

        st.eq_preset = "Jazz".into();
        st.eq_preamp = -1.5;
        let again = Equalizer::from_state(Arc::new(DspParams::new()), &st);
        assert_eq!(again.preset(), EqPreset::Named("Jazz"));
        assert_eq!(again.preamp(), -1.5);
        assert_eq!(again.gain(0), 3.0);
    }
}
