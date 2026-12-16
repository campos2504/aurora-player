//! Árvore de pastas da biblioteca (só pastas que contêm músicas, direta ou indiretamente).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::library::{Track, TrackIx, fold};

#[derive(Clone, Debug, Default)]
pub struct FolderNode {
    pub path: PathBuf,
    pub name: String,
    pub parent: Option<usize>,
    /// Subpastas, em ordem alfabética.
    pub children: Vec<usize>,
    /// Faixas diretamente nesta pasta (na ordem da biblioteca).
    pub tracks: Vec<TrackIx>,
    /// Faixas nesta pasta e em todas as subpastas.
    pub total: usize,
    pub cover: Option<PathBuf>,
}

/// Monta a árvore a partir do ancestral comum de todas as pastas com músicas.
/// Devolve os nós (o primeiro é a raiz) — vazio se não houver faixas.
pub fn build(tracks: &[Track]) -> Vec<FolderNode> {
    let mut direct: BTreeMap<PathBuf, Vec<TrackIx>> = BTreeMap::new();
    for (i, t) in tracks.iter().enumerate() {
        let dir = t.path.parent().map(Path::to_path_buf).unwrap_or_default();
        direct.entry(dir).or_default().push(TrackIx::new(i));
    }
    let Some(first) = direct.keys().next().cloned() else { return Vec::new() };
    let common = direct.keys().fold(first, |acc, d| common_prefix(&acc, d));

    // Raiz + cada pasta com faixas + os ancestrais até a raiz.
    let mut dirs: BTreeMap<PathBuf, usize> = BTreeMap::new();
    dirs.insert(common.clone(), 0);
    for d in direct.keys() {
        for a in d.ancestors() {
            if a == common || !a.starts_with(&common) {
                break;
            }
            dirs.insert(a.to_path_buf(), 0);
        }
    }
    // A ordem do BTreeMap põe a raiz primeiro e todo pai antes dos filhos.
    for (i, v) in dirs.values_mut().enumerate() {
        *v = i;
    }
    let mut nodes: Vec<FolderNode> =
        dirs.keys()
            .map(|p| FolderNode {
                path: p.clone(),
                name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| {
                    if p.as_os_str().is_empty() { "Pastas".into() } else { p.display().to_string() }
                }),
                tracks: direct.get(p).cloned().unwrap_or_default(),
                ..Default::default()
            })
            .collect();
    for i in 1..nodes.len() {
        let parent = nodes[i].path.parent().and_then(|p| dirs.get(p).copied()).unwrap_or(0);
        nodes[i].parent = Some(parent);
        nodes[parent].children.push(i);
    }
    let names: Vec<String> = nodes.iter().map(|n| fold(&n.name)).collect();
    for n in &mut nodes {
        n.children.sort_by(|&a, &b| names[a].cmp(&names[b]));
    }
    // Filhos vêm depois dos pais: acumula de trás para frente. A capa é a da própria pasta
    // ou a da primeira subpasta (em ordem alfabética) que tiver uma.
    for i in (0..nodes.len()).rev() {
        let own = nodes[i].tracks.iter().find_map(|&t| tracks[t.index()].cover.clone());
        let children = std::mem::take(&mut nodes[i].children);
        nodes[i].total = nodes[i].tracks.len() + children.iter().map(|&c| nodes[c].total).sum::<usize>();
        nodes[i].cover = own.or_else(|| children.iter().find_map(|&c| nodes[c].cover.clone()));
        nodes[i].children = children;
    }
    nodes
}

/// Todas as faixas de uma pasta e das subpastas, pasta por pasta.
pub fn tracks_recursive(nodes: &[FolderNode], node: usize) -> Vec<TrackIx> {
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        let Some(f) = nodes.get(n) else { continue };
        out.extend_from_slice(&f.tracks);
        stack.extend(f.children.iter().rev());
    }
    out
}

/// Caminho da raiz até a pasta (para a trilha de navegação).
pub fn breadcrumb(nodes: &[FolderNode], node: usize) -> Vec<usize> {
    let mut out = vec![node];
    let mut cur = node;
    while let Some(p) = nodes.get(cur).and_then(|n| n.parent) {
        out.push(p);
        cur = p;
    }
    out.reverse();
    out
}

fn common_prefix(a: &Path, b: &Path) -> PathBuf {
    a.components().zip(b.components()).take_while(|(x, y)| x == y).map(|(x, _)| x).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ixs(v: &[usize]) -> Vec<TrackIx> {
        v.iter().map(|&i| TrackIx::new(i)).collect()
    }

    fn t(path: &str) -> Track {
        Track { path: PathBuf::from(path), title: path.into(), ..Default::default() }
    }

    #[test]
    fn builds_tree_from_common_root() {
        let tracks = vec![
            t("/m/Rock/Band/A/01.mp3"),
            t("/m/Rock/Band/A/02.mp3"),
            t("/m/Rock/Band/B/01.mp3"),
            t("/m/Jazz/x.flac"),
            t("/m/loose.mp3"),
        ];
        let nodes = build(&tracks);
        let root = &nodes[0];
        assert_eq!(root.path, PathBuf::from("/m"));
        assert_eq!(root.total, 5);
        assert_eq!(root.tracks, ixs(&[4]));
        let names: Vec<&str> = root.children.iter().map(|&c| nodes[c].name.as_str()).collect();
        assert_eq!(names, vec!["Jazz", "Rock"]);
        let rock = root.children[1];
        assert_eq!(nodes[rock].total, 3);
        assert!(nodes[rock].tracks.is_empty());
        let band = nodes[rock].children[0];
        assert_eq!(nodes[band].children.len(), 2);
        let a = nodes[band].children[0];
        assert_eq!(nodes[a].tracks, ixs(&[0, 1]));
        assert_eq!(
            breadcrumb(&nodes, a).iter().map(|&n| nodes[n].name.as_str()).collect::<Vec<_>>(),
            vec!["m", "Rock", "Band", "A"]
        );
        let mut all = tracks_recursive(&nodes, rock);
        all.sort();
        assert_eq!(all, ixs(&[0, 1, 2]));
        assert_eq!(tracks_recursive(&nodes, 0).len(), 5);
    }

    #[test]
    fn single_folder_and_empty() {
        assert!(build(&[]).is_empty());
        let nodes = build(&[t("/x/y/a.mp3"), t("/x/y/b.mp3")]);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].name, "y");
        assert_eq!(nodes[0].tracks, ixs(&[0, 1]));
    }
}
