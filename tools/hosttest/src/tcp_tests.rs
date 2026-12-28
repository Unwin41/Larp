//! TCP testleri: saf hesaplar (tcpwire, tcpbuf) ve benzetimli bir hat
//! üzerinde tcp.rs'in kendisi (net::sim).

use crate::net::tcpbuf::*;
use crate::net::tcpwire::*;

// ───────────────────────────── Seçenekler ─────────────────────────────

mod options {
    use super::*;

    const NONE: Options = Options { mss: DEFAULT_MSS, wscale: None, sack: false };

    #[test]
    fn roundtrip() {
        let o = syn_options(1460, Some(6), false);
        assert_eq!(o, [2, 4, 5, 180, 1, 3, 3, 6]);
        assert_eq!(parse_options(&o), Options { mss: 1460, wscale: Some(6), sack: false });
        let o = syn_options(1460, None, false);
        assert_eq!(o, [2, 4, 5, 180]);
        assert_eq!(parse_options(&o), Options { mss: 1460, wscale: None, sack: false });
    }

    #[test]
    fn linux_syn() {
        // MSS, SACK izni, zaman damgası, NOP, ölçek 7
        let o = [2, 4, 5, 0xb4, 4, 2, 8, 10, 1, 2, 3, 4, 0, 0, 0, 0, 1, 3, 3, 7];
        assert_eq!(parse_options(&o), Options { mss: 1460, wscale: Some(7), sack: true });
    }

    #[test]
    fn limits() {
        assert_eq!(parse_options(&[]), NONE);
        assert_eq!(parse_options(&[3, 3, 14]).wscale, Some(14));
        assert_eq!(parse_options(&[3, 3, 15]).wscale, Some(14));
        assert_eq!(parse_options(&[3, 3, 255]).wscale, Some(14));
        // MSS 0 gönderme döngüsünü kilitlerdi.
        assert_eq!(parse_options(&[2, 4, 0, 0]).mss, 64);
    }

    #[test]
    fn malformed() {
        assert_eq!(parse_options(&[3, 0, 7, 0]), NONE); // sıfır uzunluk
        assert_eq!(parse_options(&[3, 1, 7, 0]), NONE);
        assert_eq!(parse_options(&[3]), NONE); // uzunluk baytı yok
        assert_eq!(parse_options(&[3, 3]), NONE); // değer yok
        assert_eq!(parse_options(&[2, 4, 5]), NONE);
        assert_eq!(parse_options(&[3, 4, 7, 7]), NONE); // yanlış uzunluk
        assert_eq!(parse_options(&[2, 3, 5, 3, 3, 7]).wscale, Some(7)); // atlanıp sürer
        assert_eq!(parse_options(&[0, 3, 3, 7]), NONE); // liste sonu
        assert_eq!(parse_options(&[8, 200, 3, 3, 7]), NONE); // alanı aşan
        // Bozuktan önce okunanlar geçerli kalır.
        assert_eq!(parse_options(&[2, 4, 5, 0xb4, 3, 0]), Options { mss: 1460, wscale: None, sack: false });
    }

    #[test]
    fn every_short_input_terminates() {
        // İlginç değerlerin 6 baytlık bütün dizilişleri
        const V: [u8; 8] = [0, 1, 2, 3, 4, 5, 14, 255];
        for i in 0..8usize.pow(6) {
            let o: Vec<u8> = (0..6).map(|k| V[i >> (3 * k) & 7]).collect();
            let r = parse_options(&o);
            assert!(r.mss >= 64 && r.wscale.is_none_or(|s| s <= MAX_SHIFT));
        }
    }

    #[test]
    fn shift_values() {
        assert_eq!(shift_for(65535), 0);
        assert_eq!(shift_for(65536), 1);
        assert_eq!(shift_for(1 << 20), 5);
        assert_eq!(shift_for(usize::MAX), 14);
        assert!((65535usize << WSCALE) >= BUF_MAX);
    }
}

// ───────────────────────────── SACK ve CUBIC ─────────────────────────────

mod sack {
    use super::*;
    use crate::net::cubic::Cubic;
    use crate::net::tcpsack::*;

    #[test]
    fn option_roundtrip() {
        assert!(sack_option(&[]).is_empty());
        let b = [(1, 2), (0xFFFF_FFF0, 5), (7, 9), (10, 20)];
        let o = sack_option(&b);
        assert_eq!(o.len(), 36);
        assert_eq!(parse_sack(&o), b);
        // Zaman damgasından sonra gelen blok; bozuk uzunluklar
        let mut t = vec![1, 1, 8, 10, 0, 0, 0, 0, 0, 0, 0, 0];
        t.extend(sack_option(&b[..1]));
        assert_eq!(parse_sack(&t), b[..1]);
        for bad in [&[5u8][..], &[5, 0], &[5, 2], &[5, 9, 0, 0, 0, 0, 0, 0, 0], &[5, 10, 0, 0], &[0, 5, 10], &[9, 1]] {
            assert!(parse_sack(bad).is_empty(), "{bad:?}");
        }
    }

    /// Aralık listesi, bayt bayt işaretlenen bir modelle aynı kalır.
    #[test]
    fn ranges_match_model() {
        const BASE: u32 = 0xFFFF_FF00; // sıra numarası başa sarar
        let mut x = 12345u32;
        let mut rnd = |n: u32| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 16) % n
        };
        for _ in 0..300 {
            let (mut r, mut m, mut una) = (Ranges::new(), vec![false; 600], 0usize);
            for _ in 0..40 {
                let a = una + rnd(500 - una as u32) as usize;
                let b = a + 1 + rnd(60) as usize;
                let fresh = m[a..b].iter().filter(|v| !**v).count();
                m[a..b].fill(true);
                assert_eq!(r.insert(BASE.wrapping_add(a as u32), BASE.wrapping_add(b as u32)), fresh);
                if rnd(8) == 0 {
                    una = (una + rnd(40) as usize).min(499);
                    m[..una].fill(false);
                    let inside = r.trim(BASE.wrapping_add(una as u32));
                    assert_eq!(inside, m[una] );
                    if inside {
                        break; // gönderici bu durumda listeyi atar
                    }
                }
                for b in r.blocks(BASE.wrapping_add(a as u32)) {
                    let (s, e) = (b.0.wrapping_sub(BASE) as usize, b.1.wrapping_sub(BASE) as usize);
                    assert!(m[s..e].iter().all(|v| *v) && !m[e] && (s == 0 || !m[s - 1]));
                }
            }
        }
    }

    #[test]
    fn loss_detection() {
        let m = MSS as u32;
        let mut b = Scoreboard::new();
        assert_eq!(b.update(0, 20 * m, &[(m, 3 * m)]), 2 * MSS);
        assert!(!b.lost(0, 20 * m)); // üstünde iki bölüm: henüz kesin değil
        assert_eq!(b.update(0, 20 * m, &[(m, 4 * m)]), MSS);
        assert!(b.lost(0, 20 * m));
        b.begin_recovery(0, 20 * MSS);
        assert_eq!(b.pipe(0, 20 * m), 16 * MSS);
        assert_eq!(b.next_hole(0, 20 * m, MSS, false), Some((0, MSS)));
        b.retransmitted(m);
        assert_eq!(b.pipe(0, 20 * m), 17 * MSS);
        assert_eq!(b.next_hole(0, 20 * m, MSS, false), None);
        // Yoldaki verinin dışı ve ters bloklar atılır
        assert_eq!(b.update(0, 20 * m, &[(0, m), (5 * m, 21 * m), (9, 8)]), 0);
        // Onay, bekletildiği söylenen verinin önünde durdu: bilgi atılır
        b.advance(m);
        assert_eq!(b.sacked_before(20 * m), 0);
    }

    /// Eğri eski pencereye ∛ ile döner ve sonra onu aşar.
    #[test]
    fn cubic_curve() {
        let mut c = Cubic::new();
        let top = 1000 * MSS;
        let mut w = c.on_loss(top);
        assert_eq!(w, 700 * MSS);
        let (mut at_k, rtt) = (0, 100);
        for now in (0..20_000).step_by(rtt) {
            // Tur başına pencere kadar onay
            let mut left = w;
            while left > 0 {
                let n = left.min(2 * MSS);
                let next = c.on_ack(w, n, now as u64, rtt as u64);
                assert!(next >= w);
                w = next;
                left -= n;
            }
            if now == 9000 {
                at_k = w; // K = ∛(300/0,4) ≈ 9,1 sn
            }
        }
        assert!((980 * MSS..1020 * MSS).contains(&at_k), "{}", at_k / MSS);
        assert!(w > 1300 * MSS, "{}", w / MSS);
    }
}

// ───────────────────────────── Alma penceresi ─────────────────────────────

mod window {
    use super::*;

    const S: u32 = 0xFFFF_F000; // sıra numarası testler sırasında başa sarar

    fn scaled(limit: usize) -> RecvWindow {
        let mut w = RecvWindow::new();
        w.start(S, true, Some(WSCALE));
        w.limit = limit;
        w
    }

    #[test]
    fn unscaled_as_before() {
        let mut w = RecvWindow::new();
        w.start(S, true, None);
        for len in [0usize, 1, 1000, 1460, 64000, 65535, 65536] {
            assert_eq!(w.advertise(S.wrapping_add(len as u32), len, false) as usize, (65536 - len).min(65535));
        }
    }

    #[test]
    fn syn_is_never_scaled() {
        let mut w = RecvWindow::new();
        w.start(S, false, Some(WSCALE));
        assert_eq!(w.advertise(S, 0, true), 65535);
        assert_eq!(w.edge(), S.wrapping_add(65535));
        // İlk ölçekli duyuru SYN'de söz verilen kenarı geri çekmez.
        assert_eq!(w.advertise(S, 0, false), 1024);
    }

    #[test]
    fn edge_never_moves_back() {
        // Uygulama hiç okumazken tam bölümler: pencere kapanana dek kenar sabit
        // ya da ileri, tampon sınırı payı aşılmaz.
        for limit in [BUF_BASE, 300_000, BUF_MAX] {
            let mut w = scaled(limit);
            let (mut nxt, mut len) = (S, 0usize);
            let mut edge = nxt.wrapping_add((w.advertise(nxt, len, false) as u32) << WSCALE);
            for _ in 0..10_000 {
                let n = (edge.wrapping_sub(nxt) as usize).min(2 * MSS);
                nxt = nxt.wrapping_add(n as u32);
                len += n;
                let e = nxt.wrapping_add((w.advertise(nxt, len, false) as u32) << WSCALE);
                assert!(le(edge, e), "kenar geri çekildi: {edge} → {e}");
                edge = e;
            }
            assert_eq!(edge, nxt, "pencere kapanmadı");
            assert!(len >= limit - 64 && len <= limit + limit / 16, "{limit}: {len}");
        }
    }

    #[test]
    fn tiny_segments_cannot_grow_buffer() {
        let mut w = scaled(BUF_BASE);
        let (mut nxt, mut len) = (S, 0usize);
        for _ in 0..500_000 {
            if w.advertise(nxt, len, false) == 0 && w.room(nxt, len) == 0 {
                break;
            }
            // Söz verilen kenara dek her bayt kabul edilmeli.
            assert!(w.room(nxt, len) >= 1 || w.edge() == nxt);
            nxt = nxt.wrapping_add(1);
            len += 1;
        }
        assert!(len <= BUF_BASE + BUF_BASE / 16 + 64, "{len}");
    }

    #[test]
    fn silly_window() {
        let mut w = scaled(BUF_BASE);
        let nxt = w.edge();
        assert_eq!(w.advertise(nxt, BUF_BASE, false), 0);
        // Bir bölümden az yer açılınca pencere kapalı kalır, bildirilmez.
        assert!(!w.update_due(nxt, BUF_BASE, BUF_BASE - 100));
        assert_eq!(w.advertise(nxt, BUF_BASE - 100, false), 0);
        assert!(w.update_due(nxt, BUF_BASE - 100, BUF_BASE - 2 * MSS));
        assert_eq!(w.advertise(nxt, BUF_BASE - 2 * MSS, false) as usize, 2 * MSS >> WSCALE);
        // Bol pencere varken her okuma ayrı ACK üretmez; sınır büyüyünce üretir.
        let mut w = scaled(BUF_BASE);
        assert!(!w.update_due(S, 4096, 0));
        w.limit = 4 * BUF_BASE;
        assert!(w.update_due(S, 4096, 0));
    }

    #[test]
    fn fin_past_closed_window() {
        let mut w = scaled(BUF_BASE);
        let nxt = w.edge().wrapping_add(1);
        assert_eq!(w.advertise(nxt, BUF_BASE, false), 0);
        assert_eq!(w.room(nxt, BUF_BASE), 0);
    }

    #[test]
    fn tuner() {
        // 100 ms RTT, her turda bir pencere dolusu okunuyor: üst sınıra dek büyür.
        let mut t = Tuner::new();
        t.rtt_sample(100);
        let (mut limit, mut rounds) = (BUF_BASE, 0);
        while limit < BUF_MAX && rounds < 20 {
            if let Some(n) = t.on_read(limit, rounds * 100, limit) {
                assert!(n >= (2 * limit).min(BUF_MAX) && n <= BUF_MAX);
                limit = n;
            }
            rounds += 1;
        }
        assert!(limit == BUF_MAX && rounds <= 6, "{limit} {rounds}");
        assert_eq!(t.on_read(limit, 10_000, limit), None);
        // Yavaş okuyan, RTT'si 0 olan ya da ölçülmemiş bağlantı büyümez.
        for rtt in [Some(100), Some(0), None] {
            let mut t = Tuner::new();
            if let Some(r) = rtt {
                t.rtt_sample(r);
            }
            for i in 0..1000 {
                assert_eq!(t.on_read(3000, i * 100, BUF_BASE), None);
            }
        }
        // Uzun aradan sonraki okuma tek turda gelmiş sayılmaz.
        let mut t = Tuner::new();
        t.rtt_sample(10);
        assert_eq!(t.on_read(1000, 0, BUF_BASE), None);
        assert_eq!(t.on_read(60_000, 5000, BUF_BASE), None);
    }
}

// ───────────────────────────── Tamponlar ─────────────────────────────

mod buffers {
    use super::*;

    #[test]
    fn byte_queue_matches_model() {
        let mut q = ByteQueue::new();
        let mut model: Vec<u8> = Vec::new();
        let mut x = 1u32;
        let mut rnd = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 8) as usize % n
        };
        for i in 0..20_000 {
            match rnd(4) {
                0 | 1 => {
                    let d: Vec<u8> = (0..rnd(9000)).map(|k| (i + k) as u8).collect();
                    assert_eq!(q.push(&d), d.len());
                    model.extend(&d);
                }
                2 => {
                    let mut b = vec![0; rnd(12_000)];
                    let n = q.pop(&mut b);
                    assert_eq!(n, b.len().min(model.len()));
                    assert_eq!(b[..n], model[..n]);
                    model.drain(..n);
                }
                _ => {
                    let n = rnd(9000);
                    q.drop_front(n);
                    model.drain(..n.min(model.len()));
                }
            }
            assert_eq!(q.len(), model.len());
            assert!(q.mem() <= model.len() + 2 * 4096);
            let at = rnd(model.len() + 1);
            let n = rnd(5000);
            assert_eq!(q.copy(at, n), &model[at..(at + n).min(model.len())]);
        }
    }

    #[test]
    fn reorder_sorted_and_bounded() {
        let base = u32::MAX - 3000; // sıra numarası sarar
        let mut r = Reorder::new();
        let at = |i: u32| base.wrapping_add(i * 1000);
        for i in [3, 1, 5, 2] {
            assert!(r.insert(base, 65536, at(i), &[i as u8; 1000]));
        }
        assert!(!r.insert(base, 65536, at(3), &[9; 1000]), "yinelenen alındı");
        assert!(!r.insert(base, 65536, base.wrapping_add(65000), &[0; 1000]), "pencere dışı alındı");
        assert!(r.pop_ready(base).is_none());
        for i in [1, 2, 3] {
            let (skip, d) = r.pop_ready(at(i)).unwrap();
            assert_eq!((skip, d[0] as u32, d.len()), (0, i, 1000));
        }
        assert!(r.pop_ready(at(4)).is_none());
        // Tümü önceden alınmış bölüm de çıkar.
        assert_eq!(r.pop_ready(at(7)).unwrap().0, 2000);
        assert!(r.is_empty() && r.mem() == 0);
        // Birer baytlık bölümler belleği kayıtlarla dolduramaz.
        for i in 0..60_000 {
            r.insert(base, 65536, base.wrapping_add(1 + 2 * i), &[1]);
        }
        assert!(r.mem() < 65536, "{}", r.mem());
    }
}

// ───────────────────────────── Benzetimli hat ─────────────────────────────

mod wire {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::net::sim::{self, B, Link};
    use crate::net::tcp::{self, State, TcpSocket};
    use crate::net::{Addr, transport_checksum};
    use crate::sync::WaitQueue;

    const SYN: u8 = 2;
    const PORT: u16 = 5000;

    fn open(link_up: impl FnOnce()) -> (Arc<TcpSocket>, Arc<TcpSocket>) {
        let l = tcp::listen(PORT, 4, Arc::new(WaitQueue)).unwrap();
        link_up();
        let c = tcp::connect(B, PORT, Arc::new(WaitQueue), None).unwrap();
        let s = l.accept(false).unwrap();
        l.close();
        (c, s)
    }

    /// İki ucu kapatır ve durumların temizlendiğini denetler.
    fn finish(c: Arc<TcpSocket>, s: Arc<TcpSocket>) {
        c.close();
        s.close();
        sim::run_ms(20_000);
        assert_eq!((c.state(), s.state()), (State::Closed, State::Closed));
        assert!(tcp::list().is_empty());
        drop((c, s));
        assert_eq!(tcp::mem_used(), 0, "tampon sayacı sıfırlanmadı");
    }

    fn byte(i: usize) -> u8 {
        (i * 31 + i / 4096) as u8
    }

    /// `from` → `to` yönünde `total` bayt aktarır, içeriği denetler; geçen süre (ms).
    fn transfer(from: &TcpSocket, to: &TcpSocket, total: usize) -> u64 {
        let begin = sim::now_us();
        let (mut sent, mut got) = (0, 0);
        let mut buf = vec![0; 65536];
        while got < total {
            while sent < total {
                let d: Vec<u8> = (sent..total.min(sent + 32768)).map(byte).collect();
                match from.send(&d, true) {
                    Ok(n) => sent += n,
                    Err(e) => {
                        assert_eq!(e, larp_abi::errno::EAGAIN);
                        break;
                    }
                }
            }
            while let Ok(n) = to.recv(&mut buf, true) {
                assert!(n > 0, "bağlantı erken kapandı");
                assert!(buf[..n].iter().enumerate().all(|(i, &b)| b == byte(got + i)), "veri bozuk ({got})");
                got += n;
            }
            assert!(sim::now_us() - begin < 600_000_000, "aktarım takıldı: {got}/{total}");
            sim::step();
        }
        (sim::now_us() - begin) / 1000
    }

    /// Bölümün sağlama toplamını yeniden hesaplar.
    fn fix_sum(dst: Addr, p: &mut [u8]) {
        p[16..18].fill(0);
        let c = transport_checksum(&sim::other(dst).0, &dst.0, 6, p);
        p[16..18].copy_from_slice(&c.to_be_bytes());
    }

    /// Hattaki her bölümden (bayraklar, pencere alanı, seçenekler) kaydı tutar.
    type Log = Arc<Mutex<Vec<(u8, u16, Vec<u8>)>>>;
    fn record(mut edit: impl FnMut(Addr, &mut Vec<u8>) -> bool + Send + 'static) -> Log {
        let log = Log::default();
        let l = log.clone();
        sim::set_hook(move |dst, p| {
            let off = (p[12] >> 4) as usize * 4;
            l.lock().unwrap().push((p[13], u16::from_be_bytes([p[14], p[15]]), p[20..off].to_vec()));
            edit(dst, p)
        });
        log
    }

    /// SYN'den ölçekleme ve SACK seçeneklerini siler (desteklemeyen karşı taraf).
    fn strip(dst: Addr, p: &mut Vec<u8>) -> bool {
        if p[13] & SYN != 0 && p.len() >= 32 {
            p[24..32].fill(1);
            fix_sum(dst, p);
        }
        true
    }

    /// Aynı pencerede dağınık 40 kayıp: hepsi zaman aşımı olmadan, yalnızca
    /// kaybolanlar yeniden gönderilerek onarılır.
    #[test]
    fn sack_repairs_many_holes() {
        let _g = sim::start(LONG);
        let (c, s) = open(|| ());
        transfer(&c, &s, 4_000_000);
        let (mut n, mut lost, mut high) = (0, 0, None);
        let sent = Arc::new(Mutex::new((0usize, 0usize)));
        let count = sent.clone();
        let (from, before) = (sim::now_us(), sim::dropped());
        sim::set_hook(move |_, p| {
            let len = p.len() - (p[12] >> 4) as usize * 4;
            if len == 0 {
                return true;
            }
            let mut c = count.lock().unwrap();
            c.0 += len;
            // Yalnızca ilk kez gönderilen bölümler düşer.
            let seq = u32::from_be_bytes(p[4..8].try_into().unwrap());
            let first = high.is_none_or(|h| lt(h, seq));
            n += first as usize;
            high = Some(if first { seq } else { high.unwrap() });
            let drop = first && n > 100 && lost < 40 && n % 5 == 0;
            lost += drop as usize;
            c.1 += drop as usize;
            !drop
        });
        transfer(&c, &s, 4_000_000);
        let ms = (sim::now_us() - from) / 1000;
        let (sent, lost) = *sent.lock().unwrap();
        assert_eq!(lost, 40);
        // Hattın kuyruğu taştıysa onlar da yeniden gönderilir, başkası değil.
        let lost = lost + (sim::dropped() - before) as usize;
        assert!(sent <= 4_000_000 + (lost + 1) * 1460, "gereksiz yeniden gönderim: {sent}, kayıp {lost}");
        assert!(ms < 1500, "{ms} ms");
        finish(c, s);
    }

    /// Her bölümün onda biri (yeniden gönderilenler dahil) düşerken ulaşmış
    /// veri zaman aşımlarında baştan yinelenmez.
    #[test]
    fn sack_survives_timeouts() {
        let _g = sim::start(LONG);
        let (c, s) = open(|| ());
        let sent = Arc::new(Mutex::new((0usize, 0usize)));
        let count = sent.clone();
        sim::set_hook(move |_, p| {
            let len = p.len() - (p[12] >> 4) as usize * 4;
            let drop = len > 0 && sim::random() % 10 == 0;
            let mut c = count.lock().unwrap();
            c.0 += len;
            c.1 += if drop { len } else { 0 };
            !drop
        });
        transfer(&c, &s, 1_000_000);
        let (sent, lost) = *sent.lock().unwrap();
        assert!(sent < 1_000_000 + lost + 100_000, "gönderilen {sent}, kaybolan {lost}");
        finish(c, s);
    }

    /// Yanıt vermeyen adrese süreli bağlanma vazgeçer ve iz bırakmaz.
    #[test]
    fn connect_timeout() {
        let _g = sim::start(LONG);
        sim::set_hook(|_, _| false);
        let from = sim::now_us();
        let r = tcp::connect(B, PORT, Arc::new(WaitQueue), Some(2000));
        assert_eq!(r.err(), Some(larp_abi::errno::ETIMEDOUT));
        assert!((2_000_000..2_100_000).contains(&(sim::now_us() - from)));
        sim::run_ms(1000);
        assert!(tcp::list().is_empty());
    }

    /// Yol küçük bölümlere izin veriyor (ICMP ile bildirilir): aktarım sürer.
    #[test]
    fn path_mtu_shrinks() {
        let _g = sim::start(LONG);
        let (c, s) = open(|| ());
        sim::set_hook(|_, p| p.len() <= 1240);
        let sent = c.send(&vec![7; 20_000], true).unwrap();
        sim::run_ms(100);
        tcp::on_too_big(B, 1220);
        let (mut got, mut buf) = (0, vec![0; 65536]);
        let from = sim::now_us();
        while got < sent && sim::now_us() - from < 5_000_000 {
            got += s.recv(&mut buf, true).unwrap_or(0);
            sim::step();
        }
        assert_eq!(got, sent);
        finish(c, s);
    }

    /// Uydurma SACK blokları bağlantıyı bozmaz: veri eksiksiz ulaşır.
    #[test]
    fn hostile_sack_blocks() {
        let _g = sim::start(Link { loss_ppm: 5000, ..LONG });
        let (c, s) = open(|| ());
        let mut n = 0u32;
        sim::set_hook(move |dst, p| {
            let off = (p[12] >> 4) as usize * 4;
            if p.len() == off && off >= 32 {
                n += 1;
                let ack = u32::from_be_bytes(p[8..12].try_into().unwrap());
                let (a, b) = match n % 5 {
                    0 => (ack.wrapping_sub(5000), ack.wrapping_sub(10)),
                    1 => (ack, ack.wrapping_add(1000)),
                    2 => (ack.wrapping_add(3000), ack.wrapping_add(1000)),
                    3 => (ack.wrapping_add(1), ack.wrapping_add(0x4000_0000)),
                    _ => return true,
                };
                p[24..28].copy_from_slice(&a.to_be_bytes());
                p[28..32].copy_from_slice(&b.to_be_bytes());
                fix_sum(dst, p);
            }
            true
        });
        transfer(&c, &s, 2_000_000);
        finish(c, s);
    }

    const LONG: Link = Link { delay_us: 50_000, rate: 12_500_000, queue: 1000, loss_ppm: 0, reorder_ppm: 0 };

    #[test]
    fn negotiated_and_syn_unscaled() {
        let _g = sim::start(LONG);
        let log = record(|_, _| true);
        let (c, s) = open(|| ());
        {
            let l = log.lock().unwrap();
            assert_eq!(l[0], (2, 65535, vec![2, 4, 5, 180, 1, 3, 3, WSCALE, 1, 1, 4, 2]));
            assert_eq!(l[1], (18, 65535, vec![2, 4, 5, 180, 1, 3, 3, WSCALE, 1, 1, 4, 2]));
            assert_eq!(l[2], (16, 1024, vec![]));
        }
        transfer(&c, &s, 100_000);
        transfer(&s, &c, 100_000);
        finish(c, s);
    }

    #[test]
    fn peer_without_scaling() {
        let _g = sim::start(LONG);
        let log = record(strip);
        let (c, s) = open(|| ());
        assert_eq!(log.lock().unwrap()[1].2, [2, 4, 5, 180], "SYN-ACK istenmeyen seçenek taşıyor");
        let t = transfer(&c, &s, 1_000_000);
        // 64 KiB / 100 ms: ne büyür ne kısılır.
        let rate = 1_000_000 / t;
        assert!((500..=660).contains(&rate), "{rate} KB/sn");
        assert!(log.lock().unwrap().iter().all(|(f, w, _)| f & SYN != 0 || *w > 30_000));
        finish(c, s);
    }

    #[test]
    fn syn_and_syn_ack_retransmitted() {
        for lost in [SYN, SYN | 16] {
            let _g = sim::start(LONG);
            let mut n = 0;
            let log = record(move |_, p| {
                n += (p[13] == lost) as u32;
                p[13] != lost || n > 2
            });
            let (c, s) = open(|| ());
            let syns: Vec<_> = log.lock().unwrap().iter().filter(|x| x.0 & SYN != 0).cloned().collect();
            assert!(syns.len() >= 4);
            assert!(syns.iter().all(|x| x.1 == 65535 && x.2 == [2, 4, 5, 180, 1, 3, 3, WSCALE, 1, 1, 4, 2]), "{syns:?}");
            // Kaybolan SYN bağlantıyı kalıcı olarak yavaşlatmaz.
            let t = transfer(&c, &s, 10_000_000);
            assert!(t < 4000, "{t} ms");
            finish(c, s);
        }
    }

    #[test]
    fn long_path_exceeds_64k_per_rtt() {
        let _g = sim::start(LONG);
        let (c, s) = open(|| ());
        for (from, to) in [(&c, &s), (&s, &c)] {
            let t = transfer(from, to, 20_000_000);
            let rate = 20_000_000 / t;
            assert!(rate > 6 * 655, "{rate} KB/sn (eski üst sınır 655)");
        }
        assert!(tcp::mem_used() < 1 << 20, "boşta bellek tutuluyor");
        finish(c, s);
    }

    #[test]
    fn loss_and_reordering() {
        for (loss_ppm, reorder_ppm, delay_us) in [(1000, 0, 25_000), (10_000, 5000, 10_000), (50_000, 20_000, 2000), (0, 50_000, 50_000)] {
            let _g = sim::start(Link { loss_ppm, reorder_ppm, delay_us, ..LONG });
            let (c, s) = open(|| ());
            transfer(&c, &s, 3_000_000);
            transfer(&s, &c, 1_000_000);
            finish(c, s);
        }
    }

    /// Hat aktarımın ortasında 3 saniye kesilir; yoldaki pencerenin bir kısmı
    /// ulaşmıştır, zaman aşımından sonra gelen ACK geri alınan snd_nxt'yi aşar.
    #[test]
    fn blackout() {
        let _g = sim::start(LONG);
        let (c, s) = open(|| ());
        transfer(&c, &s, 10_000_000);
        let from = sim::now_us() + 300_000;
        let mut n = 0;
        sim::set_hook(move |_, _| {
            n += 1;
            // Kesintiden önce de her 50 paketten biri düşer: karşıda delikler kalsın.
            let now = sim::now_us();
            !(from..from + 3_000_000).contains(&now) && (now > from || n % 50 != 0)
        });
        let t = transfer(&c, &s, 10_000_000);
        assert!(t < 20_000, "{t} ms");
        finish(c, s);
    }

    #[test]
    fn stalled_reader_and_zero_window() {
        let _g = sim::start(Link { delay_us: 20_000, ..LONG });
        let log = record(|_, _| true);
        let (c, s) = open(|| ());
        // Önce sınır büyüsün, sonra uygulama okumayı bıraksın.
        transfer(&c, &s, 8_000_000);
        let data: Vec<u8> = (0..6_000_000).map(byte).collect();
        let mut sent = 0;
        let begin = sim::now_us();
        while sim::now_us() - begin < 200_000_000 {
            sent += c.send(&data[sent..], true).unwrap_or(0);
            sim::step();
        }
        // Yoklamalar 200 saniyede bağlantıyı düşürmedi, bellek sınırlı kaldı.
        assert_eq!(c.state(), State::Established);
        assert_eq!(log.lock().unwrap().last().unwrap().1, 0, "pencere kapanmadı");
        assert!(sent < data.len() && tcp::mem_used() <= 2 * BUF_MAX + BUF_MAX / 8, "{}", tcp::mem_used());
        // Okuma başlayınca akış hemen sürer.
        let mut buf = vec![0; 10_000];
        let (mut got, begin) = (0, sim::now_us());
        while got < data.len() {
            while let Ok(n) = s.recv(&mut buf, true) {
                assert_eq!(buf[..n], data[got..got + n]);
                got += n;
            }
            sent += c.send(&data[sent..], true).unwrap_or(0);
            sim::step();
        }
        let t = (sim::now_us() - begin) / 1000;
        assert!(t < 5000, "{t} ms");
        finish(c, s);
    }

    #[test]
    fn many_connections_stay_in_budget() {
        // 160 MB'lık makinede bütçe 20 MB: okumayan 400 bağlantı bunu aşamaz.
        let _g = sim::start(Link { delay_us: 1000, rate: 1 << 30, queue: 100_000, ..LONG });
        let conns: Vec<_> = (0..400).map(|_| open(|| ())).collect();
        let data = vec![7u8; 200_000];
        let mut sent = vec![0usize; conns.len()];
        for _ in 0..50 {
            for (i, (c, _)) in conns.iter().enumerate() {
                sent[i] += c.send(&data, true).unwrap_or(0);
            }
            sim::run_ms(20);
        }
        let used = tcp::mem_used();
        assert!(used > 15 << 20 && used < 30 << 20, "{used}");
        // Okunmaya başlayınca hepsi yeniden akar.
        let mut buf = vec![0; 65536];
        let mut got = vec![0usize; conns.len()];
        for _ in 0..3000 {
            for (i, (_, s)) in conns.iter().enumerate() {
                while let Ok(n) = s.recv(&mut buf, true) {
                    got[i] += n;
                }
            }
            sim::run_ms(20);
        }
        assert_eq!(got, sent, "takılan bağlantı var");
        assert!(sent.iter().all(|&n| n >= 16 * 1024));
        for (c, s) in conns {
            c.close();
            s.close();
        }
        sim::run_ms(60_000);
        assert_eq!(tcp::mem_used(), 0);
    }

    #[test]
    fn zero_mss_does_not_hang() {
        let _g = sim::start(LONG);
        sim::set_hook(|dst, p| {
            if p[13] & SYN != 0 {
                p[22..24].fill(0);
                fix_sum(dst, p);
            }
            true
        });
        let (c, s) = open(|| ());
        transfer(&c, &s, 20_000);
        finish(c, s);
    }

    /// Hız tablosu (denetim yapmaz): `make unit` içinde koşmaz, elle çalıştırılır:
    /// `cargo test --release olcum -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn olcum() {
        for (name, link) in [
            ("1 Gbit/sn, 1 ms", Link { delay_us: 500, rate: 125_000_000, queue: 1000, ..LONG }),
            ("100 Mbit/sn, 20 ms", Link { delay_us: 10_000, ..LONG }),
            ("100 Mbit/sn, 100 ms", LONG),
            ("1 Gbit/sn, 100 ms", Link { rate: 125_000_000, ..LONG }),
            ("100 Mbit/sn, 200 ms", Link { delay_us: 100_000, ..LONG }),
            ("100 Mbit/sn, 100 ms, kuyruk 200", Link { queue: 200, ..LONG }),
            ("20 Mbit/sn, 40 ms, kuyruk 100", Link { delay_us: 20_000, rate: 2_500_000, queue: 100, ..LONG }),
            ("20 Mbit/sn, 40 ms, kuyruk 500", Link { delay_us: 20_000, rate: 2_500_000, queue: 500, ..LONG }),
            ("1 Gbit/sn, 10 ms, kuyruk 64", Link { delay_us: 5000, rate: 125_000_000, queue: 64, ..LONG }),
            ("100 Mbit/sn, 50 ms, %0,1 kayıp", Link { delay_us: 25_000, loss_ppm: 1000, ..LONG }),
            ("100 Mbit/sn, 50 ms, %0,01 kayıp", Link { delay_us: 25_000, loss_ppm: 100, ..LONG }),
        ] {
            let mut rates = [0; 3];
            for (r, total) in rates.iter_mut().zip([1_000_000, 10_000_000, 60_000_000]) {
                let _g = sim::start(link);
                let (c, s) = open(|| ());
                *r = total as u64 / transfer(&c, &s, total);
                c.close();
                s.close();
                sim::run_ms(20_000);
            }
            println!("{name:<34} 1 MB: {:>6}  10 MB: {:>6}  60 MB: {:>6} KB/sn", rates[0], rates[1], rates[2]);
        }
    }
}
