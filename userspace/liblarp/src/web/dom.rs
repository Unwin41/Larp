//! Belge ağacını değiştiren işlemler (betikler için): düğüm oluşturma, taşıma,
//! kopyalama, seçiciyle arama ve HTML'e geri yazma.
//!
//! Düğüm numaraları kalıcıdır; ağaçtan kopan düğüm, betikte ona ulaşan kimse
//! kalmayınca [`Document::free`] ile boşa çıkar ve numarası yeniden kullanılır.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::html::{self, Attrs, BODY, DOCUMENT, Document, HEAD, HTML, Kind, NONE, Node, NodeId};
use super::selector::{Order, Selector, Tree};

impl Document {
    /// `n`, `x`in kendisi ya da atası mı
    pub fn within(&self, n: NodeId, mut x: NodeId) -> bool {
        while x != NONE && x < self.nodes.len() {
            if x == n {
                return true;
            }
            x = self.nodes[x].parent;
        }
        false
    }

    /// Alana hiç değer yazılmamış mı
    pub fn value_is_empty(&self, n: NodeId) -> bool {
        match self.values.get(&n) {
            Some(v) => v.is_empty(),
            None if self.tag(n) == "textarea" => self.children(n).is_empty(),
            None => self.attr(n, "value").is_none_or(str::is_empty),
        }
    }

    pub fn is_element(&self, n: NodeId) -> bool {
        matches!(self.nodes[n].kind, Kind::Element { .. })
    }

    fn push(&mut self, kind: Kind) -> NodeId {
        self.add(Node { parent: NONE, children: Vec::new(), kind })
    }

    /// Ağaca bağlı olmayan yeni düğüm
    pub fn create(&mut self, kind: Kind) -> NodeId {
        let template = matches!(&kind, Kind::Element { tag, .. } if tag == "template");
        let n = self.push(kind);
        if template {
            let c = self.push(Kind::Fragment);
            self.contents.insert(n, c);
        }
        n
    }

    /// `n`, `of`nin içinde mi (kendisi de sayılır)
    pub fn inside(&self, mut n: NodeId, of: NodeId) -> bool {
        while n != of {
            n = self.nodes[n].parent;
            if n == NONE {
                return false;
            }
        }
        true
    }

    pub fn connected(&self, n: NodeId) -> bool {
        self.inside(n, DOCUMENT)
    }

    /// Bağlı olduğu ağacın en üstteki düğümü
    pub fn root(&self, mut n: NodeId) -> NodeId {
        while self.nodes[n].parent != NONE {
            n = self.nodes[n].parent;
        }
        n
    }

    pub fn index(&self, n: NodeId) -> Option<usize> {
        let p = self.nodes[n].parent;
        (p != NONE).then(|| self.nodes[p].children.iter().position(|&c| c == n))?
    }

    /// Düğümü ebeveyninden ayırır. Belgenin iskeleti ayrılamaz.
    pub fn detach(&mut self, n: NodeId) -> bool {
        if n <= DOCUMENT {
            return false;
        }
        let p = self.nodes[n].parent;
        if p != NONE {
            // Sondan aramak: listeler çoğunlukla sondan boşaltılır
            if let Some(i) = self.nodes[p].children.iter().rposition(|&c| c == n) {
                self.nodes[p].children.remove(i);
            }
            self.nodes[n].parent = NONE;
        }
        true
    }

    /// `child`i `before`nin önüne (yoksa sona) koyar; parça ise içindekileri taşır.
    /// Eklenen düğümleri döndürür, geçersiz isteklerde None.
    pub fn insert(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) -> Option<Vec<NodeId>> {
        if matches!(self.nodes[parent].kind, Kind::Text(_) | Kind::Comment(_)) || self.inside(parent, child) || child <= DOCUMENT {
            return None;
        }
        if before.is_some_and(|b| self.nodes[b].parent != parent) {
            return None;
        }
        let fragment = matches!(self.nodes[child].kind, Kind::Fragment);
        let list = if fragment { core::mem::take(&mut self.nodes[child].children) } else { alloc::vec![child] };
        // Kendinin önüne koymak: yerinde kalır
        let before = if before == Some(child) { self.index(child).and_then(|i| self.nodes[parent].children.get(i + 1).copied()) } else { before };
        if !fragment {
            self.detach(child);
        }
        for &c in &list {
            self.nodes[c].parent = parent;
        }
        let kids = &mut self.nodes[parent].children;
        match before.and_then(|b| kids.iter().rposition(|&c| c == b)) {
            Some(i) => drop(kids.splice(i..i, list.iter().copied())),
            None => kids.extend_from_slice(&list),
        }
        Some(list)
    }

    pub fn attrs(&self, n: NodeId) -> &[(String, String)] {
        match &self.nodes[n].kind {
            Kind::Element { attrs, .. } => attrs,
            _ => &[],
        }
    }

    pub fn attrs_mut(&mut self, n: NodeId) -> Option<&mut Attrs> {
        match &mut self.nodes[n].kind {
            Kind::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    pub fn set_attr(&mut self, n: NodeId, name: &str, value: String) {
        let Some(a) = self.attrs_mut(n) else { return };
        match a.iter_mut().find(|(k, _)| k == name) {
            Some(e) => e.1 = value,
            None => a.push((name.to_string(), value)),
        }
    }

    pub fn remove_attr(&mut self, n: NodeId, name: &str) -> bool {
        let Some(a) = self.attrs_mut(n) else { return false };
        let len = a.len();
        a.retain(|(k, _)| k != name);
        a.len() != len
    }

    /// `textContent`: betik ve stil içleri dahil bütün metin
    pub fn text_content(&self, n: NodeId) -> String {
        match &self.nodes[n].kind {
            Kind::Text(t) | Kind::Comment(t) => t.clone(),
            _ => self.descendants(n).filter_map(|c| if let Kind::Text(t) = &self.nodes[c].kind { Some(t.as_str()) } else { None }).collect(),
        }
    }

    /// Alanların o anki değerleri de kopyalanır.
    fn twin(&mut self, n: NodeId) -> NodeId {
        let c = self.create(self.nodes[n].kind.clone());
        if let Some(v) = self.values.get(&n).cloned() {
            self.values.insert(c, v);
        }
        if let Some(&v) = self.checks.get(&n) {
            self.checks.insert(c, v);
        }
        c
    }

    pub fn copy(&mut self, n: NodeId, deep: bool) -> NodeId {
        let c = self.twin(n);
        if deep {
            // Yığın: (kaynak, hedef)
            let mut todo = alloc::vec![(n, c)];
            while let Some((from, to)) = todo.pop() {
                for k in self.nodes[from].children.clone() {
                    let nk = self.twin(k);
                    self.nodes[nk].parent = to;
                    self.nodes[to].children.push(nk);
                    todo.push((k, nk));
                }
                if let (Some(&a), Some(&b)) = (self.contents.get(&from), self.contents.get(&to)) {
                    todo.push((a, b));
                }
            }
        }
        c
    }

    /// Ayrıştırmadan sonra: `<template>` içerikleri ağaçtan ayrı parçalara taşınır.
    pub fn split_templates(&mut self) {
        for n in 0..self.nodes.len() {
            if self.tag(n) == "template" && !self.contents.contains_key(&n) {
                let kids = core::mem::take(&mut self.nodes[n].children);
                let f = self.push(Kind::Fragment);
                for &k in &kids {
                    self.nodes[k].parent = f;
                }
                self.nodes[f].children = kids;
                self.contents.insert(n, f);
            }
        }
    }

    /// Belge sırasında `a`, `b`den önce mi geliyor (aynı ağaçta olmalılar)
    pub fn precedes(&self, a: NodeId, b: NodeId) -> bool {
        let path = |mut n: NodeId| {
            let mut v = Vec::new();
            while let Some(i) = self.index(n) {
                v.push(i);
                n = self.nodes[n].parent;
            }
            v.reverse();
            v
        };
        path(a) < path(b)
    }

    /// `root`un altında seçicilerden birine uyan düğümler
    pub fn query(&self, root: NodeId, list: &[Selector], first: bool) -> Vec<NodeId> {
        // Sık görülen `#kimlik`, `.sınıf`, `etiket` için sıra bilgisi gerekmez
        let order = if list.iter().all(|s| s.is_simple()) { Order::default() } else { Order::new(self) };
        let tree = Tree { doc: self, order: &order };
        let hits = self.descendants(root).filter(|&n| self.is_element(n) && list.iter().any(|s| s.generated.is_none() && s.matches(tree, n)));
        if first { hits.take(1).collect() } else { hits.collect() }
    }

    pub fn matches(&self, n: NodeId, list: &[Selector]) -> bool {
        let order = if list.iter().all(|s| s.is_simple()) { Order::default() } else { Order::new(self) };
        list.iter().any(|s| s.generated.is_none() && s.matches(Tree { doc: self, order: &order }, n))
    }

    // ───────────────────────────── HTML'e yazma ─────────────────────────────

    pub fn inner_html(&self, n: NodeId) -> String {
        let mut s = String::new();
        let from = self.contents.get(&n).copied().unwrap_or(n);
        for &c in self.children(from) {
            self.write(c, &mut s, 0);
        }
        s
    }

    pub fn outer_html(&self, n: NodeId) -> String {
        let mut s = String::new();
        self.write(n, &mut s, 0);
        s
    }

    fn write(&self, n: NodeId, out: &mut String, depth: usize) {
        if depth > 400 {
            return;
        }
        match &self.nodes[n].kind {
            Kind::Text(t) => {
                let p = self.nodes[n].parent;
                if p != NONE && matches!(self.tag(p), "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript") {
                    out.push_str(t);
                } else {
                    escape(t, false, out);
                }
            }
            Kind::Comment(t) => {
                out.push_str("<!--");
                out.push_str(t);
                out.push_str("-->");
            }
            Kind::Fragment => self.children(n).iter().for_each(|&c| self.write(c, out, depth + 1)),
            Kind::Element { tag, attrs } => {
                if tag == html::UNFORMAT {
                    return self.children(n).iter().for_each(|&c| self.write(c, out, depth + 1));
                }
                out.push('<');
                out.push_str(tag);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    escape(v, true, out);
                    out.push('"');
                }
                out.push('>');
                if html::is_void(tag) {
                    return;
                }
                let from = self.contents.get(&n).copied().unwrap_or(n);
                self.children(from).iter().for_each(|&c| self.write(c, out, depth + 1));
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
            }
        }
    }

    /// `alive` olmayan kopuk ağaçları siler; numaraları yeniden kullanılır.
    /// Döndürdüğü: boşalan düğümler.
    pub fn free(&mut self, alive: &dyn Fn(NodeId) -> bool) -> Vec<NodeId> {
        let mut keep = alloc::vec![false; self.nodes.len()];
        for n in 0..self.nodes.len() {
            if self.nodes[n].parent == NONE && (n == DOCUMENT || alive(n)) {
                keep[n] = true;
            }
        }
        // İçerik parçaları şablonlarıyla yaşar: ağaçları gezerken eklenir
        let mut stack: Vec<NodeId> = (0..keep.len()).filter(|&n| keep[n]).collect();
        while let Some(n) = stack.pop() {
            for &c in self.nodes[n].children.iter().chain(self.contents.get(&n)) {
                if !keep[c] {
                    keep[c] = true;
                    stack.push(c);
                }
            }
        }
        for n in [BODY, HTML, HEAD] {
            keep[n] = true;
        }
        // Zaten boş olanlar yeniden sayılmaz
        self.spare.iter().for_each(|&n| keep[n] = true);
        let gone: Vec<NodeId> = (0..keep.len()).filter(|&n| !keep[n]).collect();
        for &n in &gone {
            self.nodes[n] = Node { parent: NONE, children: Vec::new(), kind: Kind::Text(String::new()) };
            self.contents.remove(&n);
            self.values.remove(&n);
            self.checks.remove(&n);
            self.rules.remove(&n);
        }
        self.spare.extend(gone.iter().rev());
        gone
    }
}

fn escape(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '<' if !attr => out.push_str("&lt;"),
            '>' if !attr => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}
