//! TCP'nin saf hesapları: seçenek çözme/kurma, sıra numarası karşılaştırma,
//! duyurulan alma penceresi (RFC 7323 ölçekleme) ve alma sınırının ayarı.
//!
//! Bu modül yalnızca `alloc` kullanır; ana makinede birim testleriyle de
//! derlenir (tools/hosttest).

use alloc::vec::Vec;

pub const MSS: usize = 1460;
/// Karşı taraf MSS bildirmezse kullanılan değer (RFC 9293)
pub const DEFAULT_MSS: usize = 536;
/// Bundan küçük MSS kabul edilmez: 0 gönderme döngüsünü ilerletmez, birkaç
/// baytlık bölümler de başlık yükünden ibaret olur.
const MIN_MSS: usize = 64;
/// RFC 7323: kaydırma en çok 14 olabilir, büyüğü 14 sayılır.
pub const MAX_SHIFT: u8 = 14;

/// Bağlantının başlangıçtaki (ve ölçeklemesiz bağlantının sürekli) alma ve
/// gönderme sınırı
pub const BUF_BASE: usize = 64 * 1024;
/// Ölçeklemeli bağlantıda sınırların büyüyebileceği üst değer
pub const BUF_MAX: usize = 2 * 1024 * 1024;
/// Bildirdiğimiz kaydırma: BUF_MAX'ı 16 bite sığdıran en küçük değer
pub const WSCALE: u8 = shift_for(BUF_MAX);

pub fn lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

pub fn le(a: u32, b: u32) -> bool {
    a == b || lt(a, b)
}

/// `max` baytlık pencereyi 16 bitlik alana sığdıran en küçük kaydırma.
pub const fn shift_for(max: usize) -> u8 {
    let mut s = 0;
    while s < MAX_SHIFT && (65535usize << s) < max {
        s += 1;
    }
    s
}

// ───────────────────────────── Seçenekler ─────────────────────────────

/// SYN bölümündeki seçenekler
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub mss: usize,
    /// Pencere ölçekleme kaydırması (karşı taraf bildirdiyse, en çok 14)
    pub wscale: Option<u8>,
    /// Karşı taraf seçmeli onay (SACK) kabul ediyor mu
    pub sack: bool,
}

/// Seçenek alanını (başlığın 20. baytından sonrası) çözer. Bozuk ya da yarım
/// bir seçenekte durulur; o ana dek okunanlar geçerlidir.
pub fn parse_options(mut o: &[u8]) -> Options {
    let mut r = Options { mss: DEFAULT_MSS, wscale: None, sack: false };
    loop {
        match *o {
            [] | [0, ..] => return r,
            [1, ..] => o = &o[1..],
            // Uzunluk türü ve kendini de sayar: 2'den küçükse ilerlenemez.
            [kind, len, ..] if len >= 2 && len as usize <= o.len() => {
                match (kind, &o[2..len as usize]) {
                    (2, &[a, b]) => r.mss = (u16::from_be_bytes([a, b]) as usize).max(MIN_MSS),
                    (3, &[s]) => r.wscale = Some(s.min(MAX_SHIFT)),
                    (4, &[]) => r.sack = true,
                    _ => {}
                }
                o = &o[len as usize..];
            }
            _ => return r,
        }
    }
}

/// SYN ya da SYN-ACK'in seçenekleri; boyu 4'ün katıdır.
pub fn syn_options(mss: u16, wscale: Option<u8>, sack: bool) -> Vec<u8> {
    let m = mss.to_be_bytes();
    let mut o = alloc::vec![2, 4, m[0], m[1]];
    if let Some(s) = wscale {
        o.extend_from_slice(&[1, 3, 3, s]);
    }
    if sack {
        o.extend_from_slice(&[1, 1, 4, 2]);
    }
    o
}

/// SACK seçeneği; blok yoksa boştur, boyu 4'ün katıdır.
pub fn sack_option(blocks: &[(u32, u32)]) -> Vec<u8> {
    if blocks.is_empty() {
        return Vec::new();
    }
    let mut o = alloc::vec![1, 1, 5, 2 + 8 * blocks.len() as u8];
    for (a, b) in blocks {
        o.extend_from_slice(&a.to_be_bytes());
        o.extend_from_slice(&b.to_be_bytes());
    }
    o
}

/// Gelen bölümdeki SACK blokları (yoksa boş; `Vec` boşken bellek ayırmaz).
pub fn parse_sack(mut o: &[u8]) -> Vec<(u32, u32)> {
    loop {
        match *o {
            [] | [0, ..] => return Vec::new(),
            [1, ..] => o = &o[1..],
            [5, len, ..] if len as usize <= o.len() && len > 2 && len % 8 == 2 => {
                let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                return o[2..len as usize].chunks_exact(8).map(|c| (be(c), be(&c[4..]))).collect();
            }
            [_, len, ..] if len >= 2 && len as usize <= o.len() => o = &o[len as usize..],
            _ => return Vec::new(),
        }
    }
}

// ───────────────────────────── Alma penceresi ─────────────────────────────

/// Duyurulan alma penceresi. Söz verilen sağ kenar (`edge`) saklanır: kenar
/// geri çekilmez ve ona dek gelen veri kabul edilir.
pub struct RecvWindow {
    /// Okunmamış veri için sınır (bayt)
    pub limit: usize,
    /// İki taraf da ölçekleme bildirdiyse kaydırma
    shift: Option<u8>,
    edge: u32,
}

impl RecvWindow {
    pub fn new() -> RecvWindow {
        RecvWindow { limit: BUF_BASE, shift: None, edge: 0 }
    }

    /// Karşı tarafın SYN'i geldi: ilk sıra numarası belli oldu. SYN'i biz
    /// gönderdiysek (`offered`) onda duyurulan pencere bu numaradan başlar.
    pub fn start(&mut self, rcv_nxt: u32, offered: bool, shift: Option<u8>) {
        self.shift = shift;
        self.edge = rcv_nxt;
        if offered {
            self.edge = rcv_nxt.wrapping_add(self.limit.min(65535) as u32);
        }
    }

    pub fn scaled(&self) -> bool {
        self.shift.is_some()
    }

    pub fn edge(&self) -> u32 {
        self.edge
    }

    /// Duyurulmuş ve henüz kullanılmamış pencere
    fn promised(&self, rcv_nxt: u32) -> usize {
        if lt(rcv_nxt, self.edge) { self.edge.wrapping_sub(rcv_nxt) as usize } else { 0 }
    }

    /// `rcv_nxt`'ten başlayarak kabul edilecek bayt sayısı; `len` okunmamış veri.
    pub fn room(&self, rcv_nxt: u32, len: usize) -> usize {
        self.promised(rcv_nxt).max(self.limit.saturating_sub(len))
    }

    /// Bölüme yazılacak 16 bitlik pencere alanı. SYN'de ölçeklenmez.
    pub fn advertise(&mut self, rcv_nxt: u32, len: usize, syn: bool) -> u16 {
        let free = self.limit.saturating_sub(len);
        let promised = self.promised(rcv_nxt);
        let shift = match self.shift {
            Some(s) if !syn => s,
            _ => {
                let w = free.max(promised).min(65535);
                self.edge = rcv_nxt.wrapping_add(w as u32);
                return w as u16;
            }
        };
        let unit = 1usize << shift;
        let mut field = if free >= promised + MSS.min(self.limit / 2) {
            free >> shift
        } else {
            // Kazanç bir bölümden az: kenarı oynatma (SWS, RFC 1122 4.2.3.3).
            // Kenar birime denk gelmiyorsa geri çekmemek için yukarı yuvarla.
            // Her yuvarlama kenarı biraz ilerletir; küçük bölümlerle bunu sonsuza
            // dek sürdüren biri tamponu şişirmesin diye payı sınırla. Pay bitince
            // aşağı yuvarlanır ama söz verilen kenara dek veri yine kabul edilir.
            let up = promised.div_ceil(unit);
            if up * unit + len <= self.limit + self.limit / 16 { up } else { promised >> shift }
        };
        field = field.min(65535);
        let edge = rcv_nxt.wrapping_add((field << shift) as u32);
        if lt(self.edge, edge) {
            self.edge = edge;
        }
        field as u16
    }

    /// Uygulama okudu: açılan yer ayrı bir ACK ile bildirilmeli mi?
    /// `before`/`after`: okumadan önceki ve sonraki okunmamış veri.
    pub fn update_due(&self, rcv_nxt: u32, before: usize, after: usize) -> bool {
        if self.shift.is_none() {
            return self.limit.saturating_sub(before) < 2 * MSS;
        }
        let promised = self.promised(rcv_nxt);
        let gain = self.limit.saturating_sub(after).saturating_sub(promised);
        // Veri aktıkça ACK'ler zaten bildirir; yalnızca gönderen durmak üzereyse
        // ya da pencere belirgin büyüdüyse (sınır artınca) ayrıca bildir.
        gain >= (2 * MSS).min(self.limit / 2) && (promised < self.limit / 4 || gain >= self.limit / 2)
    }
}

/// Alma sınırının ayarı: uygulama bir gidiş-dönüş süresinde sınırın yarısından
/// çoğunu okuyorsa hattı daraltan pencere olabilir, sınır büyütülür. Okumayan
/// uygulamanın ya da kısa gecikmeli bağlantının sınırı büyümez.
pub struct Tuner {
    /// Ölçülen en küçük RTT (ms); 0 ise 64 KiB zaten yeter, ayar yapılmaz
    rtt: Option<u64>,
    /// Süren ölçüm dönemi: başlangıcı ve okunan bayt
    start: Option<u64>,
    copied: usize,
    /// El sıkışmadan ölçüm yoksa: bir pencere dolusu verinin geliş süresi
    mark: Option<(u32, u64)>,
}

impl Tuner {
    pub const fn new() -> Tuner {
        Tuner { rtt: None, start: None, copied: 0, mark: None }
    }

    pub fn rtt_sample(&mut self, ms: u64) {
        self.rtt = Some(self.rtt.map_or(ms, |r| r.min(ms)));
    }

    /// Sıralı veri geldi. `edge`: şu an duyurulan pencerenin sonu.
    pub fn on_data(&mut self, rcv_nxt: u32, edge: u32, now: u64) {
        match self.mark {
            Some((end, at)) if le(end, rcv_nxt) => {
                self.rtt_sample(now.saturating_sub(at).max(1));
                self.mark = Some((edge, now));
            }
            None => self.mark = Some((edge, now)),
            _ => {}
        }
    }

    /// Uygulama `n` bayt okudu; sınır büyümeliyse yeni değeri döner.
    pub fn on_read(&mut self, n: usize, now: u64, limit: usize) -> Option<usize> {
        self.copied += n;
        let start = *self.start.get_or_insert(now);
        let rtt = self.rtt? as usize;
        let elapsed = now.saturating_sub(start) as usize;
        if elapsed < rtt.max(1) {
            return None;
        }
        let per_rtt = (self.copied as u64 * rtt as u64 / elapsed as u64) as usize;
        self.start = Some(now);
        self.copied = 0;
        // Yavaş başlangıçtaki gönderen her turda ikiye katlar: bir tur önde kal.
        (2 * per_rtt > limit && limit < BUF_MAX).then(|| (3 * per_rtt).max(2 * limit).min(BUF_MAX))
    }
}
