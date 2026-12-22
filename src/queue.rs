//! Fila de reprodução: ordem, embaralhamento e repetição.

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

use crate::library::TrackIx;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn cycle(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

/// Itens são faixas da biblioteca ([`TrackIx`]); `pos` e os índices recebidos pelos métodos
/// são posições na fila.
#[derive(Clone, Debug)]
pub struct Queue<T = TrackIx> {
    pub items: Vec<T>,
    pub pos: Option<usize>,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Ordem original (antes do embaralhamento), para restaurar ao desligá-lo.
    original: Vec<T>,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self { items: Vec::new(), pos: None, shuffle: false, repeat: Repeat::Off, original: Vec::new() }
    }
}

impl<T: Copy + PartialEq> Queue<T> {
    pub fn current(&self) -> Option<T> {
        self.pos.and_then(|p| self.items.get(p).copied())
    }

    /// Substitui a fila e começa em `start` (índice dentro de `items`).
    pub fn set(&mut self, items: Vec<T>, start: usize) {
        self.original = items.clone();
        self.items = items;
        self.pos = if self.items.is_empty() { None } else { Some(start.min(self.items.len() - 1)) };
        if self.shuffle {
            self.shuffle_rest(true);
        }
    }

    /// Restaura uma fila salva sem reembaralhar.
    pub fn restore(&mut self, items: Vec<T>, pos: Option<usize>) {
        self.original = items.clone();
        self.pos = pos.filter(|&p| p < items.len());
        self.items = items;
    }

    fn shuffle_rest(&mut self, current_first: bool) {
        let mut rng = rand::rng();
        match self.pos {
            Some(p) if current_first => {
                let current = self.items.remove(p);
                self.items.shuffle(&mut rng);
                self.items.insert(0, current);
                self.pos = Some(0);
            }
            _ => self.items.shuffle(&mut rng),
        }
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        if on {
            self.original = self.items.clone();
            self.shuffle_rest(true);
        } else {
            let current = self.current();
            // Mantém itens adicionados depois do embaralhamento.
            let mut restored: Vec<T> = self.original.iter().copied().filter(|i| self.items.contains(i)).collect();
            for i in &self.items {
                if !restored.contains(i) {
                    restored.push(*i);
                }
            }
            self.items = restored;
            self.pos = current.and_then(|c| self.items.iter().position(|&i| i == c));
        }
    }

    /// Avança. `user` indica comando explícito (ignora repetir-uma).
    pub fn next(&mut self, user: bool) -> Option<T> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        if !user && self.repeat == Repeat::One {
            return self.current();
        }
        let next = self.pos.map_or(0, |p| p + 1);
        if next < len {
            self.pos = Some(next);
        } else if self.repeat != Repeat::Off || user {
            if self.shuffle && self.repeat == Repeat::All {
                self.pos = None;
                self.shuffle_rest(false);
            }
            if self.repeat == Repeat::Off {
                return None;
            }
            self.pos = Some(0);
        } else {
            return None;
        }
        self.current()
    }

    pub fn prev(&mut self) -> Option<T> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        let p = self.pos.unwrap_or(0);
        self.pos = Some(if p == 0 { if self.repeat == Repeat::All { len - 1 } else { 0 } } else { p - 1 });
        self.current()
    }

    pub fn jump(&mut self, index: usize) -> Option<T> {
        if index < self.items.len() {
            self.pos = Some(index);
        }
        self.current()
    }

    pub fn play_next(&mut self, track: T) {
        let at = self.pos.map_or(0, |p| p + 1).min(self.items.len());
        self.items.insert(at, track);
        self.original.push(track);
    }

    pub fn append(&mut self, tracks: impl IntoIterator<Item = T>) {
        for t in tracks {
            self.items.push(t);
            self.original.push(t);
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.items.len() {
            return;
        }
        let removed = self.items.remove(index);
        if let Some(pos) = self.original.iter().position(|&i| i == removed) {
            self.original.remove(pos);
        }
        self.pos = match self.pos {
            Some(p) if index < p => Some(p - 1),
            Some(p) if index == p => {
                if self.items.is_empty() {
                    None
                } else {
                    Some(p.min(self.items.len() - 1))
                }
            }
            other => other,
        };
    }

    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.pos = self.pos.map(|p| {
            if p == from {
                to
            } else if from < p && to >= p {
                p - 1
            } else if from > p && to <= p {
                p + 1
            } else {
                p
            }
        });
    }

    /// Move vários itens para a posição `to` (arrastar e soltar), mantendo a faixa atual.
    /// Retorna as novas posições dos itens movidos.
    pub fn move_items(&mut self, indices: &[usize], to: usize) -> Vec<usize> {
        let order = move_order(self.items.len(), indices, to);
        self.items = order.iter().map(|&i| self.items[i]).collect();
        self.pos = self.pos.and_then(|p| order.iter().position(|&i| i == p));
        moved_positions(&order, indices)
    }

    /// Remove vários itens (em ordem decrescente, para os índices não se deslocarem).
    pub fn remove_many(&mut self, indices: &[usize]) {
        let mut sorted = indices.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        for &i in sorted.iter().rev() {
            self.remove(i);
        }
    }

    /// Remove tudo exceto a faixa atual.
    pub fn clear_upcoming(&mut self) {
        match self.current() {
            Some(c) => {
                self.items = vec![c];
                self.original = vec![c];
                self.pos = Some(0);
            }
            None => {
                self.items.clear();
                self.original.clear();
            }
        }
    }

    /// Remapeia índices após a biblioteca ser reconstruída.
    pub fn remap(&mut self, map: impl Fn(T) -> Option<T>) {
        // Pela posição, não pela faixa: ela pode aparecer mais de uma vez na fila.
        self.pos = self.pos.filter(|_| self.current().and_then(&map).is_some());
        self.pos = self.pos.map(|p| self.items[..p].iter().filter(|&&i| map(i).is_some()).count());
        self.items = self.items.iter().filter_map(|&i| map(i)).collect();
        self.original = self.original.iter().filter_map(|&i| map(i)).collect();
    }
}

/// Nova ordem (índices antigos) de uma lista de `len` itens após mover `indices` para `to`.
/// Os itens movidos mantêm a ordem relativa. Soltando acima do primeiro item movido, o bloco
/// entra antes do alvo; abaixo, entra depois dele (o alvo é sempre a linha sob o cursor).
pub fn move_order(len: usize, indices: &[usize], to: usize) -> Vec<usize> {
    let mut moved: Vec<usize> = indices.iter().copied().filter(|&i| i < len).collect();
    moved.sort_unstable();
    moved.dedup();
    if moved.is_empty() || to >= len {
        return (0..len).collect();
    }
    let mut rest: Vec<usize> = (0..len).filter(|i| moved.binary_search(i).is_err()).collect();
    let at = if moved.binary_search(&to).is_ok() {
        // Soltou sobre um dos próprios itens: o bloco se junta na posição dele.
        rest.iter().take_while(|&&i| i < to).count()
    } else if to > moved[0] {
        rest.iter().take_while(|&&i| i <= to).count()
    } else {
        rest.iter().take_while(|&&i| i < to).count()
    };
    rest.splice(at..at, moved);
    rest
}

/// Novas posições dos `indices` numa ordem produzida por [`move_order`].
pub fn moved_positions(order: &[usize], indices: &[usize]) -> Vec<usize> {
    let indices: std::collections::HashSet<usize> = indices.iter().copied().collect();
    order.iter().enumerate().filter(|(_, i)| indices.contains(i)).map(|(p, _)| p).collect()
}

/// Aplica [`move_order`] a um vetor. Retorna as novas posições dos itens movidos.
pub fn move_indices<T>(items: &mut Vec<T>, indices: &[usize], to: usize) -> Vec<usize> {
    let order = move_order(items.len(), indices, to);
    let mut old: Vec<Option<T>> = std::mem::take(items).into_iter().map(Some).collect();
    *items = order.iter().filter_map(|&i| old[i].take()).collect();
    moved_positions(&order, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Queue = super::Queue<usize>;

    #[test]
    fn remap_keeps_position_with_repeated_tracks() {
        let mut q = Queue::default();
        q.restore(vec![1, 5, 2, 3, 4, 5], Some(5));
        q.remap(|i| (i != 2).then_some(i * 10));
        assert_eq!((q.items.clone(), q.pos), (vec![10, 50, 30, 40, 50], Some(4)));
        q.remap(|i| (i != 50).then_some(i));
        assert_eq!(q.pos, None);
    }

    fn moved(v: &[char], indices: &[usize], to: usize) -> (String, Vec<usize>) {
        let mut v = v.to_vec();
        let pos = move_indices(&mut v, indices, to);
        (v.into_iter().collect(), pos)
    }

    #[test]
    fn move_indices_cases() {
        let v = ['a', 'b', 'c', 'd', 'e'];
        // Um item para baixo: ocupa o lugar do alvo.
        assert_eq!(moved(&v, &[1], 3), ("acdbe".into(), vec![3]));
        // Um item para cima.
        assert_eq!(moved(&v, &[3], 1), ("adbce".into(), vec![1]));
        // Vários, para o fim, mantendo a ordem relativa.
        assert_eq!(moved(&v, &[3, 1], 4), ("acebd".into(), vec![3, 4]));
        // Vários, para o começo.
        assert_eq!(moved(&v, &[2, 4], 0), ("ceabd".into(), vec![0, 1]));
        // Alvo no meio do bloco: entra depois do alvo.
        assert_eq!(moved(&v, &[1, 4], 2), ("acbed".into(), vec![2, 3]));
        // Soltar sobre um item do próprio bloco o reúne ali.
        assert_eq!(moved(&v, &[0, 2], 2), ("bacde".into(), vec![1, 2]));
        assert_eq!(moved(&v, &[1, 2], 2), ("abcde".into(), vec![1, 2]));
        // Índices inválidos ou alvo fora da lista: nada muda.
        assert_eq!(moved(&v, &[9], 1).0, "abcde");
        assert_eq!(moved(&v, &[1], 9).0, "abcde");
    }

    #[test]
    fn queue_move_items_keeps_current() {
        let mut q = Queue::default();
        q.set(vec![10, 11, 12, 13, 14], 2);
        let pos = q.move_items(&[0, 1], 4);
        assert_eq!(q.items, vec![12, 13, 14, 10, 11]);
        assert_eq!(pos, vec![3, 4]);
        assert_eq!(q.current(), Some(12));
        assert_eq!(q.pos, Some(0));
        // Movendo a própria faixa atual.
        q.move_items(&[0], 2);
        assert_eq!(q.items, vec![13, 14, 12, 10, 11]);
        assert_eq!(q.current(), Some(12));
    }

    #[test]
    fn queue_remove_many() {
        let mut q = Queue::default();
        q.set(vec![10, 11, 12, 13, 14], 3);
        q.remove_many(&[1, 4, 1]);
        assert_eq!(q.items, vec![10, 12, 13]);
        assert_eq!(q.current(), Some(13));
        // Removendo a atual: passa para a seguinte.
        q.remove_many(&[0, 2]);
        assert_eq!(q.items, vec![12]);
        assert_eq!(q.current(), Some(12));
    }

    #[test]
    fn linear_advance_and_end() {
        let mut q = Queue::default();
        q.set(vec![10, 11, 12], 0);
        assert_eq!(q.next(false), Some(11));
        assert_eq!(q.next(false), Some(12));
        assert_eq!(q.next(false), None);
    }

    #[test]
    fn repeat_all_wraps_and_repeat_one_sticks() {
        let mut q = Queue::default();
        q.set(vec![1, 2], 1);
        q.repeat = Repeat::All;
        assert_eq!(q.next(false), Some(1));
        q.repeat = Repeat::One;
        assert_eq!(q.next(false), Some(1));
        assert_eq!(q.next(true), Some(2));
    }

    #[test]
    fn shuffle_keeps_current_and_restores_order() {
        let mut q = Queue::default();
        q.set((0..50).collect(), 7);
        q.set_shuffle(true);
        assert_eq!(q.current(), Some(7));
        assert_eq!(q.pos, Some(0));
        let mut sorted = q.items.clone();
        sorted.sort();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>());
        q.set_shuffle(false);
        assert_eq!(q.items, (0..50).collect::<Vec<_>>());
        assert_eq!(q.current(), Some(7));
    }

    #[test]
    fn remove_and_move_keep_current() {
        let mut q = Queue::default();
        q.set(vec![1, 2, 3, 4], 2);
        q.remove(0);
        assert_eq!(q.current(), Some(3));
        q.move_item(2, 0);
        assert_eq!(q.items, vec![4, 2, 3]);
        assert_eq!(q.current(), Some(3));
        q.play_next(9);
        assert_eq!(q.items, vec![4, 2, 3, 9]);
    }
}
