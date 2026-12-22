//! Atualização automática da biblioteca: observa as pastas (crate `notify`), agrupa os eventos
//! (debounce) e calcula uma atualização incremental — faixas novas/alteradas, removidas e
//! renomeadas — em vez de reescanear tudo.
//!
//! Os eventos do sistema variam muito entre plataformas (no macOS uma renomeação chega como dois
//! caminhos soltos), então o tipo do evento é só uma pista: o que vale é o estado do disco quando
//! a atualização é calculada.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::event::{AccessKind, EventKind, ModifyKind, RenameMode};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::formats::cue;
use crate::fsutil::mtime_secs;
use crate::library::{Track, is_audio, read_track};
use crate::state::PersistedState;

/// Silêncio exigido antes de aplicar as mudanças acumuladas.
pub const DEBOUNCE: Duration = Duration::from_secs(2);

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp"))
}

/// Arquivo novo que vira faixas virtuais (CUE embutido ou folha .cue na pasta): o reescaneamento
/// completo é quem sabe dividi-lo.
fn needs_cue_split(path: &Path) -> bool {
    let sibling_cue = path
        .parent()
        .and_then(|d| fs::read_dir(d).ok())
        .is_some_and(|entries| entries.filter_map(|e| e.ok()).any(|e| cue::is_cue(&e.path())));
    sibling_cue || cue::embedded(path).is_some()
}

/// Caminhos tocados desde a última atualização.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeSet {
    pub paths: BTreeSet<PathBuf>,
    /// Renomeações informadas pelo sistema com os dois caminhos (de, para).
    pub renames: Vec<(PathBuf, PathBuf)>,
    /// O sistema perdeu eventos: só um reescaneamento completo é confiável.
    pub rescan: bool,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && !self.rescan
    }

    pub fn add(&mut self, event: &notify::Event) {
        if matches!(event.kind, EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_)))
            && !matches!(event.kind, EventKind::Access(AccessKind::Close(notify::event::AccessMode::Write)))
        {
            return;
        }
        if event.need_rescan() {
            self.rescan = true;
        }
        if let EventKind::Modify(ModifyKind::Name(RenameMode::Both)) = event.kind
            && let [from, to] = event.paths.as_slice()
        {
            self.renames.push((from.clone(), to.clone()));
        }
        self.paths.extend(event.paths.iter().cloned());
    }

    pub fn merge(&mut self, other: ChangeSet) {
        self.paths.extend(other.paths);
        self.renames.extend(other.renames);
        self.rescan |= other.rescan;
    }
}

/// Observadores das pastas da biblioteca e o acumulador de eventos.
pub struct LibraryWatcher {
    roots: Vec<PathBuf>,
    _watcher: Option<RecommendedWatcher>,
    rx: mpsc::Receiver<notify::Result<notify::Event>>,
    pending: ChangeSet,
    last_event: Option<Instant>,
    /// Pastas que não puderam ser observadas (unidade de rede, limite do inotify…).
    pub failed: Vec<(PathBuf, String)>,
}

impl LibraryWatcher {
    /// Observa cada pasta recursivamente (e arquivos soltos diretamente). Falhas não são fatais:
    /// ficam em `failed` e o "Reescanear" manual continua valendo.
    pub fn new(roots: Vec<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut failed = Vec::new();
        let watcher = match notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        }) {
            Ok(mut w) => {
                for root in &roots {
                    let mode = if root.is_dir() { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
                    if let Err(err) = w.watch(root, mode) {
                        log::warn!("não foi possível observar {}: {err}", root.display());
                        failed.push((root.clone(), err.to_string()));
                    }
                }
                Some(w)
            }
            Err(err) => {
                log::warn!("observador de arquivos indisponível: {err}");
                failed.extend(roots.iter().map(|r| (r.clone(), err.to_string())));
                None
            }
        };
        Self { roots, _watcher: watcher, rx, pending: ChangeSet::default(), last_event: None, failed }
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Recolhe os eventos; devolve as mudanças quando houver `quiet` de silêncio desde o último.
    pub fn poll(&mut self, quiet: Duration) -> Option<ChangeSet> {
        while let Ok(res) = self.rx.try_recv() {
            match res {
                Ok(event) => self.pending.add(&event),
                Err(err) => {
                    log::warn!("observador de arquivos: {err}");
                    if err.paths.is_empty() {
                        self.pending.rescan = true;
                    }
                    self.pending.paths.extend(err.paths);
                }
            }
            self.last_event = Some(Instant::now());
        }
        if self.pending.is_empty() || self.last_event.is_some_and(|at| at.elapsed() < quiet) {
            return None;
        }
        Some(std::mem::take(&mut self.pending))
    }

    /// Devolve mudanças que não puderam ser aplicadas agora.
    pub fn requeue(&mut self, changes: ChangeSet) {
        self.pending.merge(changes);
        self.last_event.get_or_insert_with(Instant::now);
    }
}

/// Resultado de uma atualização incremental.
#[derive(Clone, Debug, Default)]
pub struct Update {
    /// Faixas novas ou relidas (substituem as de mesmo caminho).
    pub upserts: Vec<Track>,
    pub removed: Vec<PathBuf>,
    /// Arquivos movidos/renomeados (de, para): favoritos, contagens e playlists acompanham.
    pub renames: Vec<(PathBuf, PathBuf)>,
    /// Mudança que só um reescaneamento completo resolve (CUE, eventos perdidos).
    pub full_rescan: bool,
}

impl Update {
    pub fn is_empty(&self) -> bool {
        self.upserts.is_empty() && self.removed.is_empty() && !self.full_rescan
    }

    /// "Biblioteca: 2 faixas novas, 1 removida".
    pub fn summary(&self, known: &dyn Fn(&Path) -> bool) -> String {
        let renamed: HashSet<&PathBuf> = self.renames.iter().map(|(_, to)| to).collect();
        let added = self.upserts.iter().filter(|t| !known(&t.path) && !renamed.contains(&t.path)).count();
        let changed = self.upserts.iter().filter(|t| known(&t.path)).count();
        let removed = self.removed.len().saturating_sub(self.renames.len());
        let mut parts = Vec::new();
        let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
        if added > 0 {
            parts.push(n(added, "faixa nova", "faixas novas"));
        }
        if changed > 0 {
            parts.push(n(changed, "atualizada", "atualizadas"));
        }
        if !self.renames.is_empty() {
            parts.push(n(self.renames.len(), "movida", "movidas"));
        }
        if removed > 0 {
            parts.push(n(removed, "removida", "removidas"));
        }
        if parts.is_empty() { "Biblioteca atualizada".into() } else { format!("Biblioteca: {}", parts.join(", ")) }
    }
}

/// Faixas da biblioteca afetadas pelas mudanças (o caminho ou uma pasta acima dele foi tocado,
/// ou uma imagem mudou na pasta delas). É o recorte que vai para o segundo plano.
pub fn relevant_tracks(tracks: &[Track], changes: &ChangeSet) -> Vec<Track> {
    let touched: HashSet<&Path> = changes
        .paths
        .iter()
        .map(PathBuf::as_path)
        .chain(changes.renames.iter().flat_map(|(a, b)| [a.as_path(), b.as_path()]))
        .collect();
    let image_dirs: HashSet<&Path> = touched.iter().filter(|p| is_image(p)).filter_map(|p| p.parent()).collect();
    tracks
        .iter()
        .filter(|t| {
            let file = t.file_path();
            file.ancestors().any(|a| touched.contains(a)) || file.parent().is_some_and(|d| image_dirs.contains(d))
        })
        .cloned()
        .collect()
}

/// Confere o disco e monta a atualização (bloqueante: rode em segundo plano).
pub fn compute_update(changes: &ChangeSet, relevant: &[Track], roots: &[PathBuf], covers_dir: &Path) -> Update {
    let mut up = Update { full_rescan: changes.rescan, ..Default::default() };
    let under_roots = |p: &Path| roots.iter().any(|r| p.starts_with(r));
    let known: HashMap<&Path, &Track> = relevant.iter().map(|t| (t.path.as_path(), t)).collect();
    let touched: BTreeSet<&Path> =
        changes.paths.iter().map(PathBuf::as_path).chain(changes.renames.iter().map(|(_, b)| b.as_path())).collect();

    // Arquivos com faixas virtuais (CUE) ou a própria folha de CUE: deixa para o reescaneamento.
    let virtual_files: HashSet<&Path> = relevant.iter().filter(|t| t.is_cue()).map(|t| t.file_path()).collect();
    if touched.iter().any(|p| cue::is_cue(p) || virtual_files.contains(*p)) {
        up.full_rescan = true;
        return up;
    }

    // Disco desconectado com o app aberto: as faixas dele não foram apagadas.
    let offline: Vec<&PathBuf> = roots.iter().filter(|r| crate::library::root_unavailable(r)).collect();
    for t in relevant {
        let file = t.file_path();
        if offline.iter().any(|r| file.starts_with(r)) {
            continue;
        }
        if !file.is_file() || !under_roots(file) {
            up.removed.push(t.path.clone());
        }
    }

    // Candidatos a (re)leitura; `true` força reler mesmo sem mudar a data (capa de pasta nova).
    let mut candidates: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for &p in &touched {
        if !under_roots(p) {
            continue;
        }
        if p.is_dir() {
            for entry in walkdir::WalkDir::new(p).follow_links(true).into_iter().filter_map(|e| e.ok()) {
                if entry.file_type().is_file() && is_audio(entry.path()) {
                    candidates.entry(entry.into_path()).or_insert(false);
                }
            }
        } else if p.is_file() && is_audio(p) {
            candidates.entry(p.to_path_buf()).or_insert(false);
        } else if is_image(p)
            && let Some(dir) = p.parent()
        {
            for t in relevant.iter().filter(|t| t.path.parent() == Some(dir) && t.path.is_file()) {
                candidates.insert(t.path.clone(), true);
            }
        }
    }
    let mut folder_covers = HashMap::new();
    for (path, force) in candidates {
        let modified = mtime_secs(&path);
        if let Some(old) = known.get(path.as_path())
            && !force
            && old.modified == modified
            && old.cover.as_ref().is_none_or(|c| c.exists())
        {
            continue;
        }
        if !known.contains_key(path.as_path()) && needs_cue_split(&path) {
            up.full_rescan = true;
            return up;
        }
        up.upserts.push(read_track(&path, modified, covers_dir, &mut folder_covers));
    }

    up.renames = detect_renames(changes, &up, &known);
    up
}

/// Diferença de duração tolerada entre duas leituras do mesmo áudio.
const SAME_AUDIO_MS: u64 = 1000;

fn same_audio(a: &Track, b: &Track) -> bool {
    a.duration_ms.abs_diff(b.duration_ms) <= SAME_AUDIO_MS
}

/// Pares (de, para) entre faixas removidas e novas: os informados pelo sistema e, para os demais,
/// a única faixa nova com o mesmo nome de arquivo ou com as mesmas tags e duração.
fn detect_renames(changes: &ChangeSet, up: &Update, known: &HashMap<&Path, &Track>) -> Vec<(PathBuf, PathBuf)> {
    let removed: HashSet<&PathBuf> = up.removed.iter().collect();
    let fresh: Vec<&Track> = up.upserts.iter().filter(|t| !known.contains_key(t.path.as_path())).collect();
    let mut taken: HashSet<&Path> = HashSet::new();
    let mut out = Vec::new();
    for (from, to) in &changes.renames {
        if removed.contains(from) && fresh.iter().any(|t| t.path == *to) && taken.insert(to.as_path()) {
            out.push((from.clone(), to.clone()));
        }
    }
    for from in &up.removed {
        if out.iter().any(|(f, _)| f == from) {
            continue;
        }
        let Some(old) = known.get(from.as_path()) else { continue };
        let by_name: Vec<&&Track> = fresh
            .iter()
            .filter(|t| {
                !taken.contains(t.path.as_path()) && t.path.file_name() == from.file_name() && same_audio(old, t)
            })
            .collect();
        let by_tags: Vec<&&Track> = fresh
            .iter()
            .filter(|t| {
                !taken.contains(t.path.as_path())
                    && !old.title.is_empty()
                    && t.title == old.title
                    && t.artist == old.artist
                    && t.album == old.album
                    && same_audio(old, t)
            })
            .collect();
        let pick = match (by_name.as_slice(), by_tags.as_slice()) {
            ([one], _) => Some(one),
            (_, [one]) => Some(one),
            _ => None,
        };
        if let Some(t) = pick {
            taken.insert(t.path.as_path());
            out.push((from.clone(), t.path.clone()));
        }
    }
    out
}

/// O que identifica uma faixa ao procurar para onde ela foi: nome do arquivo e/ou tags.
type MoveKey<'a> = (Option<&'a OsStr>, [&'a str; 3]);
type MoveCriterion = for<'a> fn(&'a Track) -> Option<MoveKey<'a>>;

fn name_key(t: &Track) -> Option<MoveKey<'_>> {
    Some((Some(t.path.file_name()?), [""; 3]))
}

fn tags_key(t: &Track) -> Option<MoveKey<'_>> {
    (!t.title.is_empty()).then_some((None, [&t.title, &t.artist, &t.album]))
}

fn name_and_tags_key(t: &Track) -> Option<MoveKey<'_>> {
    Some((name_key(t)?.0, tags_key(t)?.1))
}

/// Faixas por chave e, em cada chave, por duração: mesmo com milhares de "01.flac", achar as de
/// duração parecida é uma busca binária.
struct MoveIndex<'a> {
    key: MoveCriterion,
    by_key: HashMap<MoveKey<'a>, Vec<(u64, usize)>>,
}

impl<'a> MoveIndex<'a> {
    /// Só entram as faixas com `free[i]`.
    fn new(key: MoveCriterion, tracks: &[&'a Track], free: &[bool]) -> Self {
        let mut by_key: HashMap<MoveKey<'a>, Vec<(u64, usize)>> = HashMap::new();
        for (i, &t) in tracks.iter().enumerate().filter(|&(i, _)| free[i]) {
            if let Some(k) = key(t) {
                by_key.entry(k).or_default().push((t.duration_ms, i));
            }
        }
        by_key.values_mut().for_each(|v| v.sort_unstable());
        Self { key, by_key }
    }

    /// Faixas com a mesma chave de `t` e duração a até [`SAME_AUDIO_MS`].
    fn candidates<'s>(&'s self, t: &'s Track) -> &'s [(u64, usize)] {
        let Some(list) = (self.key)(t).and_then(|k| self.by_key.get(&k)) else { return &[] };
        let start = list.partition_point(|&(d, _)| d < t.duration_ms.saturating_sub(SAME_AUDIO_MS));
        let end = list.partition_point(|&(d, _)| d <= t.duration_ms.saturating_add(SAME_AUDIO_MS));
        &list[start..end]
    }
}

/// A única candidata de `t` somando todos os índices (`None` se não há ou se há mais de uma).
fn only_candidate(t: &Track, indexes: &[MoveIndex]) -> Option<usize> {
    let mut found = None;
    for index in indexes {
        match index.candidates(t) {
            [] => {}
            [(_, i)] if found.is_none_or(|f| f == *i) => found = Some(*i),
            _ => return None,
        }
    }
    found
}

/// Pares (de, para) dos arquivos movidos ou renomeados entre a biblioteca anterior e o resultado
/// de uma varredura completa, que não tem eventos do sistema para dizer o que mudou (o app estava
/// fechado). Consulta o disco: rode em segundo plano.
///
/// Só conta como movida a faixa cujo arquivo não existe mais numa pasta acessível de `roots` (um
/// disco desconectado não moveu nada), e só se a candidata é única nos dois sentidos: na dúvida,
/// é melhor não dar os favoritos de uma música a outra.
pub fn detect_moved(
    previous: &HashMap<PathBuf, Track>,
    tracks: &[Track],
    roots: &[PathBuf],
) -> Vec<(PathBuf, PathBuf)> {
    let fresh: Vec<&Track> = tracks.iter().filter(|t| !t.is_cue() && !previous.contains_key(&t.path)).collect();
    if fresh.is_empty() || previous.is_empty() {
        return Vec::new();
    }
    let present: HashSet<&Path> = tracks.iter().map(|t| t.path.as_path()).collect();
    let (offline, online): (Vec<&PathBuf>, Vec<&PathBuf>) =
        roots.iter().partition(|r| crate::library::root_unavailable(r));
    let mut gone: Vec<&Track> = previous
        .values()
        .filter(|t| {
            let file = t.file_path();
            !t.is_cue()
                && !present.contains(t.path.as_path())
                && online.iter().any(|r| file.starts_with(r))
                && !offline.iter().any(|r| file.starts_with(r))
                && !file.exists()
        })
        .collect();
    gone.sort_by(|a, b| a.path.cmp(&b.path));

    let mut gone_free = vec![true; gone.len()];
    let mut fresh_free = vec![true; fresh.len()];
    let mut out = Vec::new();
    // Primeiro quem bate em tudo: ao mover uma coleção inteira, os "01.flac" de cada álbum se
    // distinguem pelas tags. Com o que sobra, basta o nome ou as tags.
    let passes: [&[MoveCriterion]; 2] = [&[name_and_tags_key], &[name_key, tags_key]];
    for criteria in passes {
        let to_fresh: Vec<MoveIndex> = criteria.iter().map(|&k| MoveIndex::new(k, &fresh, &fresh_free)).collect();
        let to_gone: Vec<MoveIndex> = criteria.iter().map(|&k| MoveIndex::new(k, &gone, &gone_free)).collect();
        for (i, old) in gone.iter().enumerate() {
            if gone_free[i]
                && let Some(j) = only_candidate(old, &to_fresh)
                && only_candidate(fresh[j], &to_gone) == Some(i)
            {
                gone_free[i] = false;
                fresh_free[j] = false;
                out.push((old.path.clone(), fresh[j].path.clone()));
            }
        }
    }
    out
}

/// Faixas de uma varredura completa em que as movidas mantêm o que o Aurora sabia delas (data de
/// entrada, loudness). Devolve também os pares (de, para), para [`migrate_state`].
pub fn follow_moved(
    previous: &HashMap<PathBuf, Track>,
    mut tracks: Vec<Track>,
    roots: &[PathBuf],
) -> (Vec<Track>, Vec<(PathBuf, PathBuf)>) {
    let renames = detect_moved(previous, &tracks, roots);
    let origin: HashMap<&Path, &Track> =
        renames.iter().filter_map(|(from, to)| Some((to.as_path(), previous.get(from)?))).collect();
    for t in &mut tracks {
        if let Some(&old) = origin.get(t.path.as_path()) {
            let added = if old.added > 0 { old.added } else { t.added };
            *t = Track { added, ..merge_track(old, std::mem::take(t)) };
        }
    }
    (tracks, renames)
}

/// Faixa relida (`new`) aproveitando o que o Aurora calculou/guardou na anterior: medições de
/// loudness (se o áudio não mudou) e qualquer campo que não vem das tags.
pub fn merge_track(old: &Track, new: Track) -> Track {
    let audio_same = old.duration_ms.abs_diff(new.duration_ms) <= 50
        && old.format == new.format
        && old.sample_rate == new.sample_rate
        && old.channels == new.channels;
    let mut t = old.clone();
    t.path = new.path;
    t.title = new.title;
    t.artist = new.artist;
    t.album = new.album;
    t.album_artist = new.album_artist;
    t.genre = new.genre;
    t.year = new.year;
    t.track_no = new.track_no;
    t.disc_no = new.disc_no;
    t.duration_ms = new.duration_ms;
    t.bitrate = new.bitrate;
    t.sample_rate = new.sample_rate;
    t.bit_depth = new.bit_depth;
    t.channels = new.channels;
    t.format = new.format;
    t.cover = new.cover;
    t.accent = new.accent;
    t.replay_gain_db = new.replay_gain_db;
    t.replay_gain_album_db = new.replay_gain_album_db;
    t.compilation = new.compilation;
    t.modified = new.modified;
    if audio_same {
        t.peak = new.peak.or(old.peak);
    } else {
        t.peak = new.peak;
        t.loudness_lufs = None;
        t.analyzed = false;
    }
    if new.replay_gain_db.is_some() {
        t.analyzed = true;
    }
    t
}

/// Aplica a atualização à lista de faixas (a ordem é refeita por `Library::from_tracks`).
pub fn merge_update(tracks: Vec<Track>, up: &Update) -> Vec<Track> {
    let now = crate::clock::now_secs();
    let mut by_path: HashMap<PathBuf, Track> = tracks.into_iter().map(|t| (t.path.clone(), t)).collect();
    let mut moved: HashMap<&PathBuf, Track> = HashMap::new();
    for (from, to) in &up.renames {
        if let Some(old) = by_path.remove(from) {
            moved.insert(to, old);
        }
    }
    for r in &up.removed {
        by_path.remove(r);
    }
    for new in &up.upserts {
        let t = match by_path.get(&new.path).or_else(|| moved.get(&new.path)) {
            Some(old) => merge_track(old, new.clone()),
            // Faixa nova: entra agora em "Adicionadas recentemente".
            None => Track { added: now, ..new.clone() },
        };
        by_path.insert(t.path.clone(), t);
    }
    by_path.into_values().collect()
}

/// Leva favoritos, contagens, avaliações, recentes, playlists e a fila salva do caminho antigo para o novo.
pub fn migrate_state(st: &mut PersistedState, renames: &[(PathBuf, PathBuf)]) {
    if renames.is_empty() {
        return;
    }
    let map: HashMap<&PathBuf, &PathBuf> = renames.iter().map(|(a, b)| (a, b)).collect();
    let fix = |p: &mut PathBuf| {
        if let Some(to) = map.get(p) {
            *p = (*to).clone();
        }
    };
    st.favorites = st.favorites.drain().map(|p| map.get(&p).map_or(p, |to| (*to).clone())).collect();
    for (from, to) in renames {
        if let Some(n) = st.play_counts.remove(from) {
            *st.play_counts.entry(to.clone()).or_insert(0) += n;
        }
        if let Some(r) = st.ratings.remove(from) {
            st.ratings.insert(to.clone(), r);
        }
        if let Some(at) = st.last_played.remove(from) {
            let e = st.last_played.entry(to.clone()).or_insert(at);
            *e = (*e).max(at);
        }
    }
    st.recent.iter_mut().for_each(fix);
    st.last_queue.iter_mut().for_each(fix);
    for pl in &mut st.playlists {
        pl.tracks.iter_mut().for_each(fix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tagedit::tests::{temp_dir, write_wav};
    use crate::tagedit::{Field, TagEdit, write_tags};

    fn tag(path: &Path, title: &str) {
        let e = TagEdit {
            fields: vec![
                (Field::Title, title.into()),
                (Field::Artist, "Artista".into()),
                (Field::Album, "Álbum".into()),
            ],
            ..Default::default()
        };
        write_tags(path, &e).unwrap();
    }

    fn scan(dir: &Path, covers: &Path) -> Vec<Track> {
        let mut cache = HashMap::new();
        let mut files: Vec<PathBuf> = walkdir::WalkDir::new(dir)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && is_audio(e.path()))
            .map(|e| e.into_path())
            .collect();
        files.sort();
        files.iter().map(|p| read_track(p, mtime_secs(p), covers, &mut cache)).collect()
    }

    fn update(tracks: Vec<Track>, changes: &ChangeSet, roots: &[PathBuf], covers: &Path) -> (Vec<Track>, Update) {
        let rel = relevant_tracks(&tracks, changes);
        let up = compute_update(changes, &rel, roots, covers);
        (merge_update(tracks, &up), up)
    }

    fn titles(tracks: &[Track]) -> Vec<String> {
        let mut v: Vec<String> = tracks.iter().map(|t| t.title.clone()).collect();
        v.sort();
        v
    }

    fn changes(paths: &[&Path]) -> ChangeSet {
        ChangeSet { paths: paths.iter().map(|p| p.to_path_buf()).collect(), ..Default::default() }
    }

    /// Atualização incremental com caminhos informados à mão (determinística).
    #[test]
    fn incremental_add_modify_remove_rename() {
        let dir = temp_dir("watch-inc");
        let covers = dir.join(".covers");
        fs::create_dir_all(&covers).unwrap();
        let music = dir.join("música");
        fs::create_dir_all(music.join("sub")).unwrap();
        let (a, b) = (music.join("a.wav"), music.join("sub/b.wav"));
        write_wav(&a, 200);
        tag(&a, "A");
        write_wav(&b, 300);
        tag(&b, "B");
        let roots = vec![music.clone()];
        let mut tracks = scan(&music, &covers);
        assert_eq!(titles(&tracks), ["A", "B"]);
        tracks.iter_mut().for_each(|t| {
            t.loudness_lufs = Some(-9.0);
            t.analyzed = true;
        });

        // Novo arquivo numa pasta nova (o evento pode vir só da pasta).
        fs::create_dir_all(music.join("novo")).unwrap();
        let c = music.join("novo/c.wav");
        write_wav(&c, 400);
        tag(&c, "C");
        let (t2, up) = update(tracks, &changes(&[&music.join("novo")]), &roots, &covers);
        assert_eq!(titles(&t2), ["A", "B", "C"]);
        assert_eq!(up.summary(&|_| false), "Biblioteca: 1 faixa nova");

        // Tags alteradas: relê e preserva a loudness medida (o áudio é o mesmo).
        tag(&a, "A2");
        let mut t2 = t2;
        t2.iter_mut().find(|t| t.path == a).unwrap().modified = 0;
        let (t3, _) = update(t2, &changes(&[&a]), &roots, &covers);
        let ta = t3.iter().find(|t| t.path == a).unwrap();
        assert_eq!((ta.title.as_str(), ta.loudness_lufs, ta.analyzed), ("A2", Some(-9.0), true));

        // Renomeado (o macOS informa os dois caminhos soltos).
        let b2 = music.join("sub/b-renomeado.wav");
        fs::rename(&b, &b2).unwrap();
        let (t4, up) = update(t3, &changes(&[&b, &b2]), &roots, &covers);
        assert_eq!(up.renames, vec![(b.clone(), b2.clone())]);
        assert_eq!(titles(&t4), ["A2", "B", "C"]);
        assert_eq!(t4.iter().find(|t| t.path == b2).unwrap().loudness_lufs, Some(-9.0));

        // Removido (o evento pode vir da pasta inteira).
        fs::remove_dir_all(music.join("novo")).unwrap();
        let (t5, up) = update(t4, &changes(&[&music.join("novo")]), &roots, &covers);
        assert_eq!(titles(&t5), ["A2", "B"]);
        assert_eq!(up.removed, vec![c.clone()]);

        // Capa de pasta nova: as faixas daquela pasta passam a usá-la.
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([200, 10, 10]));
        let cover = music.join("sub/cover.png");
        img.save(&cover).unwrap();
        let (t6, _) = update(t5, &changes(&[&cover]), &roots, &covers);
        assert_eq!(t6.iter().find(|t| t.path == b2).unwrap().cover.as_deref(), Some(cover.as_path()));
        assert!(t6.iter().find(|t| t.path == a).unwrap().cover.is_none());

        // Fora das pastas da biblioteca: ignorado.
        let outside = dir.join("fora.wav");
        write_wav(&outside, 100);
        let (t7, up) = update(t6, &changes(&[&outside]), &roots, &covers);
        assert!(up.is_empty());
        assert_eq!(t7.len(), 2);
    }

    #[test]
    fn cue_changes_ask_for_full_rescan() {
        let dir = temp_dir("watch-cue");
        let flac = dir.join("disco.flac");
        let virt = Track { path: cue::virtual_path(&flac, 1), source_path: Some(flac.clone()), ..Default::default() };
        let up = compute_update(
            &changes(&[&flac]),
            &relevant_tracks(&[virt], &changes(&[&flac])),
            std::slice::from_ref(&dir),
            &dir,
        );
        assert!(up.full_rescan);
        let up = compute_update(&changes(&[&dir.join("disco.cue")]), &[], std::slice::from_ref(&dir), &dir);
        assert!(up.full_rescan);
    }

    #[test]
    fn rename_migrates_stats_keys() {
        let (a, b, c) = (PathBuf::from("/m/a.mp3"), PathBuf::from("/m/b.mp3"), PathBuf::from("/m/c.mp3"));
        let mut st = PersistedState::default();
        st.favorites.insert(a.clone());
        st.play_counts.insert(a.clone(), 5);
        st.play_counts.insert(b.clone(), 2);
        st.recent = vec![c.clone(), a.clone()];
        st.ratings.insert(a.clone(), 4);
        st.last_played.insert(a.clone(), 100);
        st.last_queue = vec![a.clone()];
        st.playlists.push(crate::state::Playlist { name: "P".into(), tracks: vec![c.clone(), a.clone()] });
        migrate_state(&mut st, &[(a.clone(), b.clone())]);
        assert!(st.favorites.contains(&b) && !st.favorites.contains(&a));
        assert_eq!(st.play_counts.get(&b), Some(&7));
        assert_eq!(st.play_counts.get(&a), None);
        assert_eq!(st.recent, vec![c.clone(), b.clone()]);
        assert_eq!((st.ratings.get(&b), st.last_played.get(&b)), (Some(&4), Some(&100)));
        assert_eq!(st.last_queue, vec![b.clone()]);
        assert_eq!(st.playlists[0].tracks, vec![c, b]);
    }

    fn song(path: &Path, title: &str, duration_ms: u64) -> Track {
        Track {
            path: path.to_path_buf(),
            title: title.into(),
            artist: "Artista".into(),
            album: "Álbum".into(),
            duration_ms,
            ..Default::default()
        }
    }

    fn by_path(tracks: &[Track]) -> HashMap<PathBuf, Track> {
        tracks.iter().map(|t| (t.path.clone(), t.clone())).collect()
    }

    /// Movido e renomeado com o app fechado: a varredura completa mantém data, loudness e estado.
    #[test]
    fn full_scan_follows_moved_and_renamed_files() {
        let dir = temp_dir("watch-moved");
        let covers = dir.join(".covers");
        let music = dir.join("música");
        fs::create_dir_all(&covers).unwrap();
        fs::create_dir_all(music.join("novo")).unwrap();
        let (a, b, c) = (music.join("a.wav"), music.join("b.wav"), music.join("c.wav"));
        for (p, title, ms) in [(&a, "A", 200), (&b, "B", 300), (&c, "C", 400)] {
            write_wav(p, ms);
            tag(p, title);
        }
        let mut old = scan(&music, &covers);
        for t in &mut old {
            t.added = 42;
            t.loudness_lufs = Some(-9.0);
            t.analyzed = true;
        }
        let (a2, b2) = (music.join("novo/a.wav"), music.join("b-renomeado.wav"));
        fs::rename(&a, &a2).unwrap();
        fs::rename(&b, &b2).unwrap();

        let fresh = scan(&music, &covers).into_iter().map(|t| Track { added: 99, ..t }).collect();
        let (tracks, renames) = follow_moved(&by_path(&old), fresh, std::slice::from_ref(&music));
        assert_eq!(renames, vec![(a.clone(), a2.clone()), (b.clone(), b2.clone())]);
        assert_eq!(titles(&tracks), ["A", "B", "C"]);
        for t in tracks.iter().filter(|t| t.path != c) {
            assert_eq!((t.added, t.loudness_lufs, t.analyzed), (42, Some(-9.0), true), "{}", t.path.display());
        }
        let mut st = PersistedState::default();
        st.favorites.insert(a);
        migrate_state(&mut st, &renames);
        assert!(st.favorites.contains(&a2));
    }

    #[test]
    fn ambiguous_moves_are_not_followed() {
        let dir = temp_dir("watch-ambiguous");
        let roots = [dir.clone()];
        let at = |p: &str| dir.join(p);
        // Uma sumiu e há duas iguais; duas iguais sumiram e só uma apareceu.
        let one = [song(&at("a/x.mp3"), "X", 1000)];
        let two = [song(&at("b/x.mp3"), "X", 1000), song(&at("c/x.mp3"), "X", 1500)];
        assert!(detect_moved(&by_path(&one), &two, &roots).is_empty());
        assert!(detect_moved(&by_path(&two), &one, &roots).is_empty());
        // O nome aponta para uma e as tags para outra.
        let split = [song(&at("b/x.mp3"), "Outra", 1000), song(&at("b/y.mp3"), "X", 1000)];
        assert!(detect_moved(&by_path(&one), &split, &roots).is_empty());
        // Duração diferente: não é a mesma gravação.
        assert!(detect_moved(&by_path(&one), &[song(&at("b/x.mp3"), "X", 2001)], &roots).is_empty());
        // Mesmo nome e duração em álbuns diferentes: as tags desempatam.
        let old = [song(&at("a/01.mp3"), "X", 1000), song(&at("b/01.mp3"), "Y", 1000)];
        let new = [song(&at("n/a/01.mp3"), "X", 1000), song(&at("n/b/01.mp3"), "Y", 1000)];
        let expected: Vec<_> = old.iter().zip(&new).map(|(o, n)| (o.path.clone(), n.path.clone())).collect();
        assert_eq!(detect_moved(&by_path(&old), &new, &roots), expected);
    }

    #[test]
    fn existing_offline_and_cue_tracks_are_not_moves() {
        let dir = temp_dir("watch-not-moved");
        let (from, to) = (dir.join("a/x.mp3"), dir.join("b/x.mp3"));
        let (old, new) = ([song(&from, "X", 1000)], [song(&to, "X", 1000)]);
        let roots = [dir.clone()];
        assert_eq!(detect_moved(&by_path(&old), &new, &roots), vec![(from.clone(), to.clone())]);
        // Raiz da faixa antiga inacessível, ou que saiu da biblioteca.
        assert!(detect_moved(&by_path(&old), &new, &[dir.clone(), dir.join("a")]).is_empty());
        assert!(detect_moved(&by_path(&old), &new, &[dir.join("b")]).is_empty());
        // Trechos de CUE seguem o arquivo do disco, não o próprio caminho.
        let cue = |t: &Track| Track { source_path: Some(dir.join("disco.flac")), ..t.clone() };
        assert!(detect_moved(&by_path(&[cue(&old[0])]), &new, &roots).is_empty());
        assert!(detect_moved(&by_path(&old), &[cue(&new[0])], &roots).is_empty());
        // O original continua lá: é uma cópia.
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::write(&from, b"x").unwrap();
        assert!(detect_moved(&by_path(&old), &new, &roots).is_empty());
    }

    /// 50 mil faixas com o mesmo nome e as mesmas tags: comparar todas com todas levaria minutos.
    #[test]
    fn detect_moved_scales_to_large_libraries() {
        let dir = temp_dir("watch-large");
        let make = |sub: &str| -> Vec<Track> {
            (0..50_000u64).map(|i| song(&dir.join(format!("{sub}/{i}/01.flac")), "Faixa", i * 3000)).collect()
        };
        let (old, new) = (by_path(&make("a")), make("b"));
        let start = Instant::now();
        assert_eq!(detect_moved(&old, &new, std::slice::from_ref(&dir)).len(), 50_000);
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    }

    /// Espera eventos reais do sistema até `cond` valer (ou o tempo acabar).
    fn wait_changes(w: &mut LibraryWatcher, cond: impl Fn(&ChangeSet) -> bool) -> ChangeSet {
        let start = Instant::now();
        let mut acc = ChangeSet::default();
        while start.elapsed() < Duration::from_secs(15) {
            if let Some(cs) = w.poll(Duration::from_millis(300)) {
                acc.merge(cs);
                if cond(&acc) {
                    return acc;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("eventos não chegaram: {acc:?}");
    }

    /// Eventos reais do `notify` numa pasta temporária: criar, alterar, renomear e apagar.
    #[test]
    fn real_watcher_events() {
        let dir = temp_dir("watch-real");
        let covers = dir.join(".covers");
        fs::create_dir_all(&covers).unwrap();
        // Caminho canônico: no macOS /var é link para /private/var e os eventos vêm com o real.
        let music = fs::canonicalize(&dir).unwrap().join("lib");
        fs::create_dir_all(&music).unwrap();
        let roots = vec![music.clone()];
        let mut w = LibraryWatcher::new(roots.clone());
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        std::thread::sleep(Duration::from_millis(300));
        let mut tracks: Vec<Track> = Vec::new();

        let a = music.join("a.wav");
        write_wav(&a, 200);
        tag(&a, "A");
        let cs = wait_changes(&mut w, |cs| cs.paths.iter().any(|p| p == &a));
        let (t, _) = update(tracks, &cs, &roots, &covers);
        tracks = t;
        assert_eq!(titles(&tracks), ["A"]);

        std::thread::sleep(Duration::from_millis(1100));
        tag(&a, "A editada");
        let cs = wait_changes(&mut w, |cs| cs.paths.iter().any(|p| p == &a));
        tracks.iter_mut().for_each(|t| t.modified = 0);
        let (t, _) = update(tracks, &cs, &roots, &covers);
        tracks = t;
        assert_eq!(titles(&tracks), ["A editada"]);

        let b = music.join("b.wav");
        fs::rename(&a, &b).unwrap();
        let cs = wait_changes(&mut w, |cs| cs.paths.iter().any(|p| p == &b) && cs.paths.iter().any(|p| p == &a));
        let (t, up) = update(tracks, &cs, &roots, &covers);
        tracks = t;
        assert_eq!(up.renames, vec![(a.clone(), b.clone())]);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].path, b);

        fs::remove_file(&b).unwrap();
        let cs = wait_changes(&mut w, |cs| cs.paths.iter().any(|p| p == &b));
        let (t, _) = update(tracks, &cs, &roots, &covers);
        assert!(t.is_empty());
    }
}
