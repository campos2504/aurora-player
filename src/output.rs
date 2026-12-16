//! Dispositivos de saída de áudio: listagem, escolha por nome (com volta ao padrão do sistema)
//! e escolha do formato do stream para o modo bit-perfect.
//!
//! O que o caminho rodio/cpal garante, medido no código das dependências:
//! - o mixer e o `Player` do rodio só reamostram/convertem canais quando a taxa ou o número de
//!   canais da fonte diferem do stream (com valores iguais o conversor é uma passagem direta);
//! - volume 1.0 e velocidade 1.0 multiplicam por 1.0 (exato);
//! - tudo trafega em `f32`. PCM inteiro de até 24 bits cabe exatamente na mantissa de 24 bits do
//!   `f32` (o symphonia divide por 2^23, o cpal multiplica de volta), então 16/24 bits passam
//!   sem perda; PCM de 32 bits inteiros perde os 8 bits menos significativos.

use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::cpal::{self, BufferSize, SampleFormat, SupportedBufferSize, SupportedStreamConfig};
use rodio::{DeviceSinkBuilder, DeviceSinkError, MixerDeviceSink};

/// Um dispositivo de saída como aparece para o usuário.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceEntry {
    pub name: String,
    pub is_default: bool,
}

/// Como o stream de saída foi aberto de fato.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    /// Nome do dispositivo aberto.
    pub device: String,
    /// O dispositivo escolhido não existe mais; abrimos o padrão do sistema.
    pub fell_back: bool,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: SampleFormat,
}

impl OutputInfo {
    /// O stream reproduz a fonte sem reamostrar nem misturar canais (e sem truncar bits de PCM ≤ 24 bits).
    /// Mais canais que a fonte é aceito: o rodio copia as amostras para os canais extras sem alterá-las.
    pub fn matches(&self, rate: u32, channels: u16) -> bool {
        self.sample_rate == rate && self.channels >= channels && lossless_carrier(self.format)
    }
}

/// Faixa de configurações aceitas pelo dispositivo (espelho simples de `SupportedStreamConfigRange`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatRange {
    pub channels: u16,
    pub min_rate: u32,
    pub max_rate: u32,
    pub format: SampleFormat,
}

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

/// Lista os dispositivos de saída (sem nomes repetidos), marcando o padrão do sistema.
pub fn list_devices() -> Vec<DeviceEntry> {
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| device_name(&d));
    let mut out: Vec<DeviceEntry> = Vec::new();
    if let Ok(devices) = host.output_devices() {
        for name in devices.filter_map(|d| device_name(&d)) {
            if !out.iter().any(|e| e.name == name) {
                out.push(DeviceEntry { is_default: default.as_deref() == Some(name.as_str()), name });
            }
        }
    }
    out
}

/// Posição do dispositivo `wanted` em `names`: nome idêntico; senão, ignorando maiúsculas e
/// espaços nas pontas (alguns sistemas mudam a grafia entre versões de driver).
pub fn match_device<S: AsRef<str>>(names: &[S], wanted: &str) -> Option<usize> {
    names.iter().position(|n| n.as_ref() == wanted).or_else(|| {
        let wanted = wanted.trim().to_lowercase();
        names.iter().position(|n| n.as_ref().trim().to_lowercase() == wanted)
    })
}

/// Dispositivo a abrir: o pedido, se existir; senão o padrão. O `bool` indica que houve a troca.
fn resolve(wanted: Option<&str>) -> Option<(cpal::Device, bool)> {
    let host = cpal::default_host();
    if let Some(wanted) = wanted {
        let devices: Vec<(cpal::Device, String)> = host
            .output_devices()
            .map(|it| it.filter_map(|d| device_name(&d).map(|n| (d, n))).collect())
            .unwrap_or_default();
        let names: Vec<&str> = devices.iter().map(|(_, n)| n.as_str()).collect();
        if let Some(i) = match_device(&names, wanted) {
            return devices.into_iter().nth(i).map(|(d, _)| (d, false));
        }
        log::warn!("dispositivo de saída “{wanted}” não encontrado; usando o padrão do sistema");
        return host.default_output_device().map(|d| (d, true));
    }
    host.default_output_device().map(|d| (d, false))
}

/// O `f32` do rodio chega a este formato sem perder bits de PCM de até 24 bits.
fn lossless_carrier(format: SampleFormat) -> bool {
    matches!(format, SampleFormat::F32 | SampleFormat::F64 | SampleFormat::I24 | SampleFormat::I32 | SampleFormat::U24 | SampleFormat::U32)
}

/// Preferência de formato: `f32` (formato nativo do mixer), depois inteiros largos, por último 16 bits.
fn format_rank(format: SampleFormat) -> Option<u8> {
    Some(match format {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I24 => 2,
        SampleFormat::F64 => 3,
        SampleFormat::U32 | SampleFormat::U24 => 4,
        SampleFormat::I16 => 5,
        SampleFormat::U16 => 6,
        SampleFormat::I64 | SampleFormat::U64 => 7,
        SampleFormat::I8 | SampleFormat::U8 => 8,
        // DSD nativo não passa pelo mixer PCM do rodio.
        _ => return None,
    })
}

/// Escolhe, entre as configurações aceitas, a que toca `rate` Hz com `channels` canais sem
/// conversão: mesma taxa obrigatória; prefere o mesmo número de canais (mais canais é aceitável,
/// a fonte é duplicada sem alterar amostras; menos canais só em último caso) e o melhor formato.
pub fn pick_format(ranges: &[FormatRange], rate: u32, channels: u16) -> Option<usize> {
    let channel_rank = |have: u16| match have.cmp(&channels) {
        std::cmp::Ordering::Equal => 0u32,
        std::cmp::Ordering::Greater => (have - channels) as u32,
        std::cmp::Ordering::Less => 1000 + (channels - have) as u32,
    };
    ranges
        .iter()
        .enumerate()
        .filter(|(_, r)| r.min_rate <= rate && rate <= r.max_rate && r.channels > 0)
        .filter_map(|(i, r)| format_rank(r.format).map(|f| (i, (channel_rank(r.channels), f))))
        .min_by_key(|(_, key)| *key)
        .map(|(i, _)| i)
}

/// Buffer pedido ao dispositivo: ~45 ms (2048 quadros a 44,1/48 kHz, proporcional acima disso),
/// dentro da faixa aceita — alguns DACs/caixas USB só aceitam até 1024 quadros.
pub fn preferred_buffer(rate: u32, range: &SupportedBufferSize) -> BufferSize {
    match *range {
        SupportedBufferSize::Range { min, max } => BufferSize::Fixed((2048 * (rate / 48_000).max(1)).clamp(min, max)),
        SupportedBufferSize::Unknown => BufferSize::Default,
    }
}

fn config_for(device: &cpal::Device, target: Option<(u32, u16)>) -> Option<SupportedStreamConfig> {
    if let Some((rate, channels)) = target
        && let Ok(supported) = device.supported_output_configs()
    {
        let supported: Vec<_> = supported.collect();
        let ranges: Vec<FormatRange> = supported
            .iter()
            .map(|c| FormatRange {
                channels: c.channels(),
                min_rate: c.min_sample_rate(),
                max_rate: c.max_sample_rate(),
                format: c.sample_format(),
            })
            .collect();
        match pick_format(&ranges, rate, channels) {
            Some(i) => return Some(supported[i].with_sample_rate(rate)),
            None => log::info!("o dispositivo não aceita {rate} Hz/{channels} canais; o rodio vai reamostrar"),
        }
    }
    device.default_output_config().ok()
}

/// Abre o stream no dispositivo `wanted` (ou no padrão). Com `target` (taxa, canais), tenta o
/// formato nativo da faixa; sem suporte, usa a configuração padrão do dispositivo.
pub fn open_sink<E>(
    wanted: Option<&str>,
    target: Option<(u32, u16)>,
    on_error: E,
) -> Result<(MixerDeviceSink, OutputInfo), DeviceSinkError>
where
    E: FnMut(cpal::Error) + Send + Clone + 'static,
{
    let info = |sink: &MixerDeviceSink, device: String, fell_back: bool| OutputInfo {
        device,
        fell_back,
        sample_rate: sink.config().sample_rate().get(),
        channels: sink.config().channel_count().get(),
        format: sink.config().sample_format(),
    };

    if let Some((device, fell_back)) = resolve(wanted) {
        let name = device_name(&device).unwrap_or_else(|| "Dispositivo de áudio".into());
        let configs = [config_for(&device, target), target.and_then(|_| device.default_output_config().ok())];
        for config in configs.into_iter().flatten() {
            for buffer in [preferred_buffer(config.sample_rate(), config.buffer_size()), BufferSize::Default] {
                let opened = DeviceSinkBuilder::from_device(device.clone()).and_then(|b| {
                    b.with_supported_config(&config).with_buffer_size(buffer).with_error_callback(on_error.clone()).open_stream()
                });
                match opened {
                    Ok(sink) => {
                        let info = info(&sink, name, fell_back);
                        return Ok((sink, info));
                    }
                    Err(err) => log::warn!("abrindo “{name}” ({config:?}, {buffer:?}): {err}"),
                }
            }
        }
        if wanted.is_some() && !fell_back {
            // O dispositivo existe mas não abriu (ocupado, formato recusado): tenta o padrão.
            return open_sink(None, target, on_error).map(|(s, mut i)| {
                i.fell_back = true;
                (s, i)
            });
        }
    }
    let sink = DeviceSinkBuilder::open_default_sink()?;
    let name = cpal::default_host().default_output_device().and_then(|d| device_name(&d)).unwrap_or_default();
    let info = info(&sink, name, wanted.is_some());
    Ok((sink, info))
}

/// Texto curto do formato de saída, ex.: "96 kHz · 24 bits".
pub fn describe(info: &OutputInfo) -> String {
    let khz = info.sample_rate as f32 / 1000.0;
    let rate = if info.sample_rate.is_multiple_of(1000) { format!("{khz:.0} kHz") } else { format!("{khz:.1} kHz") };
    match info.format {
        SampleFormat::F32 => format!("{rate} · 32 bits float"),
        SampleFormat::F64 => format!("{rate} · 64 bits float"),
        f => format!("{rate} · {} bits", f.bits_per_sample()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(channels: u16, min: u32, max: u32, format: SampleFormat) -> FormatRange {
        FormatRange { channels, min_rate: min, max_rate: max, format }
    }

    #[test]
    fn device_match_exact_then_case_insensitive() {
        let names = ["MacBook Pro Speakers", "DAC USB", "dac usb "];
        assert_eq!(match_device(&names, "dac usb "), Some(2));
        assert_eq!(match_device(&names, "DAC USB"), Some(1));
        assert_eq!(match_device(&names, "  macbook pro speakers"), Some(0));
        assert_eq!(match_device(&names, "AirPods"), None);
        assert_eq!(match_device::<&str>(&[], "x"), None);
    }

    #[test]
    fn picks_matching_rate_and_channels() {
        let ranges = [
            range(2, 44_100, 44_100, SampleFormat::F32),
            range(2, 48_000, 48_000, SampleFormat::F32),
            range(2, 96_000, 96_000, SampleFormat::F32),
        ];
        assert_eq!(pick_format(&ranges, 96_000, 2), Some(2));
        assert_eq!(pick_format(&ranges, 44_100, 2), Some(0));
        assert_eq!(pick_format(&ranges, 192_000, 2), None);
    }

    #[test]
    fn picks_inside_continuous_ranges() {
        // ALSA/WASAPI costumam informar faixas contínuas.
        let ranges = [range(2, 8_000, 192_000, SampleFormat::I16), range(2, 8_000, 192_000, SampleFormat::I32)];
        assert_eq!(pick_format(&ranges, 88_200, 2), Some(1));
    }

    #[test]
    fn prefers_exact_channels_then_more_channels() {
        let ranges = [
            range(8, 48_000, 48_000, SampleFormat::F32),
            range(2, 48_000, 48_000, SampleFormat::I16),
            range(1, 48_000, 48_000, SampleFormat::F32),
        ];
        assert_eq!(pick_format(&ranges, 48_000, 2), Some(1));
        assert_eq!(pick_format(&ranges, 48_000, 1), Some(2));
        assert_eq!(pick_format(&ranges, 48_000, 6), Some(0));
        // Só menos canais que a faixa: aceita como último recurso.
        assert_eq!(pick_format(&ranges[2..], 48_000, 2), Some(0));
    }

    #[test]
    fn prefers_float_then_wide_integers_and_skips_dsd() {
        let ranges = [
            range(2, 44_100, 44_100, SampleFormat::DsdU32),
            range(2, 44_100, 44_100, SampleFormat::I16),
            range(2, 44_100, 44_100, SampleFormat::I24),
        ];
        assert_eq!(pick_format(&ranges, 44_100, 2), Some(2));
        assert_eq!(pick_format(&ranges[..1], 44_100, 2), None);
    }

    #[test]
    fn buffer_is_clamped_to_device_range() {
        let small = SupportedBufferSize::Range { min: 14, max: 1024 };
        assert_eq!(preferred_buffer(44_100, &small), BufferSize::Fixed(1024));
        let wide = SupportedBufferSize::Range { min: 15, max: 16_384 };
        assert_eq!(preferred_buffer(48_000, &wide), BufferSize::Fixed(2048));
        assert_eq!(preferred_buffer(192_000, &wide), BufferSize::Fixed(8192));
        assert_eq!(preferred_buffer(96_000, &SupportedBufferSize::Unknown), BufferSize::Default);
    }

    #[test]
    fn output_match_requires_rate_channels_and_wide_format() {
        let info = OutputInfo {
            device: "DAC".into(),
            fell_back: false,
            sample_rate: 96_000,
            channels: 2,
            format: SampleFormat::F32,
        };
        assert!(info.matches(96_000, 2));
        assert!(!info.matches(44_100, 2));
        assert!(info.matches(96_000, 1));
        assert!(!info.matches(96_000, 6));
        assert!(!OutputInfo { format: SampleFormat::I16, ..info.clone() }.matches(96_000, 2));
        assert_eq!(describe(&info), "96 kHz · 32 bits float");
        assert_eq!(describe(&OutputInfo { sample_rate: 44_100, format: SampleFormat::I24, ..info }), "44.1 kHz · 24 bits");
    }
}
