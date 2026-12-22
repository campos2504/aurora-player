//! Trecho de uma fonte: começa em `start` e para exatamente em `end` (faixas de CUE).
//!
//! As posições vistas de fora são relativas ao início do trecho: `try_seek(pos)` busca
//! `start + pos` na fonte, e o rastreador de posição do rodio (que conta a partir do
//! começo de cada fonte enfileirada) já mostra o tempo da faixa, não o do arquivo.

use std::time::Duration;

use anyhow::{Result, anyhow};
use rodio::Source;
use rodio::source::SeekError;

pub struct Segment<S: Source> {
    inner: S,
    start: Duration,
    end: Option<Duration>,
    /// Amostras (não quadros) que ainda podem sair; `None` = até o fim da fonte.
    samples_left: Option<u64>,
    /// Canal da próxima amostra (para manter o alinhamento ao buscar).
    phase: u16,
}

/// Quadro correspondente ao instante `t` (arredondado para baixo, em inteiros: os limites
/// de duas faixas consecutivas caem no mesmo quadro, sem sobra nem buraco).
pub fn frame_at(t: Duration, rate: u32) -> u64 {
    (t.as_nanos() * rate as u128 / 1_000_000_000) as u64
}

impl<S: Source> Segment<S> {
    /// Posiciona a fonte em `start`. Falha se a fonte não aceitar busca.
    pub fn new(mut inner: S, start: Duration, end: Option<Duration>) -> Result<Self> {
        if !start.is_zero() {
            inner.try_seek(start).map_err(|e| anyhow!("não foi possível ir ao início da faixa: {e}"))?;
        }
        let mut segment = Segment { inner, start, end, samples_left: None, phase: 0 };
        segment.samples_left = segment.remaining_from(start);
        Ok(segment)
    }

    fn remaining_from(&self, at: Duration) -> Option<u64> {
        let end = self.end?;
        let rate = self.inner.sample_rate().get();
        let channels = self.inner.channels().get() as u64;
        let frames = frame_at(end, rate).saturating_sub(frame_at(at, rate));
        Some((frames * channels).saturating_sub(self.phase as u64))
    }

    pub fn start(&self) -> Duration {
        self.start
    }
}

impl<S: Source> Iterator for Segment<S> {
    type Item = rodio::Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(left) = &mut self.samples_left {
            if *left == 0 {
                return None;
            }
            *left -= 1;
        }
        let sample = self.inner.next()?;
        self.phase += 1;
        if self.phase >= self.inner.channels().get() {
            self.phase = 0;
        }
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lo, hi) = self.inner.size_hint();
        match self.samples_left {
            Some(left) => {
                let left = left as usize;
                (lo.min(left), Some(hi.map_or(left, |h| h.min(left))))
            }
            None => (lo, hi),
        }
    }
}

impl<S: Source> Source for Segment<S> {
    fn current_span_len(&self) -> Option<usize> {
        // Sem limitar ao que falta do trecho: `Some(0)` diz ao rodio que a fonte acabou e ele lê o
        // formato da seguinte na fila (o aviso de término, mono), estalando na emenda das faixas.
        self.inner.current_span_len()
    }

    super::delegate_source!(inner: channels, sample_rate);

    fn total_duration(&self) -> Option<Duration> {
        match self.end {
            Some(end) => Some(end.saturating_sub(self.start)),
            None => self.inner.total_duration().map(|d| d.saturating_sub(self.start)),
        }
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let target = self.start + pos;
        let target = match self.end {
            Some(end) => target.min(end),
            None => target,
        };
        self.inner.try_seek(target)?;
        // O decodificador do rodio preserva o canal corrente ao buscar; contamos igual.
        self.samples_left = self.remaining_from(target);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use std::num::NonZero;

    /// Fonte estéreo a 1 kHz em que cada quadro vale o próprio índice.
    fn ramp(frames: usize) -> SamplesBuffer {
        let samples: Vec<f32> = (0..frames).flat_map(|i| [i as f32, -(i as f32)]).collect();
        SamplesBuffer::new(NonZero::new(2).unwrap(), NonZero::new(1000).unwrap(), samples)
    }

    #[test]
    fn plays_exactly_between_start_and_end() {
        let seg = Segment::new(ramp(5000), Duration::from_millis(1000), Some(Duration::from_millis(2500))).unwrap();
        assert_eq!(seg.total_duration(), Some(Duration::from_millis(1500)));
        let out: Vec<f32> = seg.collect();
        assert_eq!(out.len(), 1500 * 2);
        assert_eq!(out[0], 1000.0);
        assert_eq!(out[1], -1000.0);
        assert_eq!(out[out.len() - 2], 2499.0);
    }

    #[test]
    fn finished_segment_does_not_report_an_empty_span() {
        let mut seg = Segment::new(ramp(3000), Duration::ZERO, Some(Duration::from_millis(1000))).unwrap();
        while seg.next().is_some() {}
        assert_ne!(seg.current_span_len(), Some(0), "o rodio leria o formato da fonte seguinte");
    }

    #[test]
    fn open_ended_segment_runs_to_end_of_file() {
        let seg = Segment::new(ramp(3000), Duration::from_millis(2000), None).unwrap();
        assert_eq!(seg.total_duration(), Some(Duration::from_millis(1000)));
        let out: Vec<f32> = seg.collect();
        assert_eq!(out.len(), 1000 * 2);
        assert_eq!(out[0], 2000.0);
    }

    #[test]
    fn seek_is_relative_to_segment_start() {
        let mut seg = Segment::new(ramp(5000), Duration::from_millis(1000), Some(Duration::from_millis(2000))).unwrap();
        seg.try_seek(Duration::from_millis(400)).unwrap();
        assert_eq!(seg.next(), Some(1400.0));
        let rest: Vec<f32> = seg.collect();
        // 600 quadros a partir de 1400, menos a amostra já lida.
        assert_eq!(rest.len(), 600 * 2 - 1);
        assert_eq!(rest[rest.len() - 2], 1999.0);

        // Buscar além do fim não toca nada do trecho seguinte.
        let mut seg = Segment::new(ramp(5000), Duration::from_millis(1000), Some(Duration::from_millis(2000))).unwrap();
        seg.try_seek(Duration::from_millis(5000)).unwrap();
        assert_eq!(seg.next(), None);
    }

    #[test]
    fn consecutive_segments_share_the_boundary_frame() {
        let a: Vec<f32> =
            Segment::new(ramp(3000), Duration::ZERO, Some(Duration::from_millis(1234))).unwrap().collect();
        let b: Vec<f32> = Segment::new(ramp(3000), Duration::from_millis(1234), None).unwrap().collect();
        assert_eq!(a.len() + b.len(), 3000 * 2);
        assert_eq!(a[a.len() - 2] + 1.0, b[0]);
        assert_eq!(frame_at(Duration::from_millis(1000), 44_100), 44_100);
        assert_eq!(frame_at(Duration::from_millis(1500), 88_200), 132_300);
    }
}
