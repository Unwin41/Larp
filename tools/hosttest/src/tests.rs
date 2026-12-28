use super::*;

// ───────────────────────────── IP parçaları ─────────────────────────────

mod frag_tests {
    use super::frag::*;

    const K: Key = ([10, 0, 2, 2], [10, 0, 2, 15], 77, 17);

    fn payload(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 % 251) as u8).collect()
    }

    #[test]
    fn split_covers_everything() {
        let parts = split(4000, 1480);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], (0, true, 0..1480));
        assert_eq!(parts[1], (1480, true, 1480..2960));
        assert_eq!(parts[2], (2960, false, 2960..4000));
        // MTU 8'in katı değilse aşağı yuvarlanır.
        assert!(split(100, 30).iter().all(|(o, _, r)| o % 8 == 0 && (r.len() % 8 == 0 || r.end == 100)));
    }

    #[test]
    fn in_order() {
        let data = payload(4000);
        let mut r = Reassembler::new();
        let parts = split(data.len(), 1480);
        let mut out = None;
        for (off, more, range) in parts {
            out = r.add(K, off, more, &data[range], 0);
        }
        assert_eq!(out.as_deref(), Some(&data[..]));
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn reversed_and_duplicated() {
        let data = payload(5000);
        let mut r = Reassembler::new();
        let parts = split(data.len(), 1000);
        let mut done = None;
        // Ters sırada, her parça iki kez (tamamlanmadan önce yinelenen parçalar).
        for (off, more, range) in parts.iter().rev().flat_map(|p| [p, p]) {
            if let Some(d) = r.add(K, *off, *more, &data[range.clone()], 0) {
                assert!(done.is_none(), "iki kez tamamlandı");
                done = Some(d);
            }
        }
        assert_eq!(done.unwrap(), data);
    }

    #[test]
    fn missing_piece_never_completes_and_expires() {
        let data = payload(3000);
        let mut r = Reassembler::new();
        for (i, (off, more, range)) in split(data.len(), 1000).into_iter().enumerate() {
            if i != 1 {
                assert!(r.add(K, off, more, &data[range], 0).is_none());
            }
        }
        assert_eq!(r.pending(), 1);
        r.expire(TIMEOUT_MS - 1);
        assert_eq!(r.pending(), 1);
        r.expire(TIMEOUT_MS);
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn rejects_oversize_and_bad_alignment() {
        let mut r = Reassembler::new();
        assert!(r.add(K, 65512, false, &[0; 8], 0).is_none());
        assert_eq!(r.pending(), 0);
        // MF bayraklı parçanın boyu 8'in katı olmalı.
        assert!(r.add(K, 0, true, &[0; 10], 0).is_none());
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn conflicting_last_fragment_drops_packet() {
        let mut r = Reassembler::new();
        assert!(r.add(K, 0, true, &[1; 16], 0).is_none());
        assert!(r.add(K, 32, false, &[2; 8], 0).is_none());
        // Farklı bir "son" parça: paket geçersiz.
        assert!(r.add(K, 16, false, &[3; 8], 0).is_none());
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn separate_keys_do_not_mix() {
        let mut r = Reassembler::new();
        let k2 = (K.0, K.1, K.2 + 1, K.3);
        assert!(r.add(K, 0, true, &[1; 8], 0).is_none());
        assert!(r.add(k2, 0, true, &[2; 8], 0).is_none());
        assert_eq!(r.add(K, 8, false, &[1; 4], 0).unwrap(), vec![1; 12]);
        assert_eq!(r.add(k2, 8, false, &[2; 4], 0).unwrap(), vec![2; 12]);
    }

    #[test]
    fn table_is_bounded() {
        let mut r = Reassembler::new();
        for id in 0..100u16 {
            r.add((K.0, K.1, id, K.3), 0, true, &[0; 8], id as u64);
        }
        assert!(r.pending() <= 16);
    }
}

// ───────────────────────────── DNS ─────────────────────────────

mod dns_tests {
    use super::dnswire::*;

    fn name(out: &mut Vec<u8>, n: &str) {
        for l in n.split('.') {
            out.push(l.len() as u8);
            out.extend_from_slice(l.as_bytes());
        }
        out.push(0);
    }

    fn rr(out: &mut Vec<u8>, owner: &[u8], ty: u16, ttl: u32, data: &[u8]) {
        out.extend_from_slice(owner);
        out.extend_from_slice(&ty.to_be_bytes());
        out.extend_from_slice(&[0, 1]);
        out.extend_from_slice(&ttl.to_be_bytes());
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(data);
    }

    /// Sorudan bir yanıt kurar: başlık + soru + `answers` kayıtları.
    fn reply(id: u16, rcode: u8, q: &str, an: u16, body: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&id.to_be_bytes());
        p.extend_from_slice(&[0x81, 0x80 | rcode]);
        p.extend_from_slice(&[0, 1]);
        p.extend_from_slice(&an.to_be_bytes());
        p.extend_from_slice(&[0, 0, 0, 0]);
        name(&mut p, q);
        p.extend_from_slice(&[0, 1, 0, 1]);
        body(&mut p);
        p
    }

    #[test]
    fn query_format() {
        let q = build_query(0x1234, "www.Ornek.com.", TYPE_A).unwrap();
        assert_eq!(&q[..2], &[0x12, 0x34]);
        assert_eq!(&q[2..4], &[0x01, 0x00]);
        assert_eq!(&q[12..], b"\x03www\x05Ornek\x03com\x00\x00\x01\x00\x01");
        assert!(build_query(1, "a..b", TYPE_A).is_none());
        assert!(build_query(1, "", TYPE_A).is_none());
        assert!(build_query(1, &"x".repeat(64), TYPE_A).is_none());
        let aaaa = build_query(1, "a.b", TYPE_AAAA).unwrap();
        assert_eq!(&aaaa[aaaa.len() - 4..], &[0, 28, 0, 1]);
    }

    #[test]
    fn simple_a_record() {
        // 0xC00C: sorudaki ada işaretçi
        let p = reply(7, 0, "ornek.com", 1, |p| rr(p, &[0xC0, 12], TYPE_A, 300, &[93, 184, 216, 34]));
        let Some(Reply::Records(a)) = parse_reply(&p, 7) else { panic!() };
        assert_eq!(a.a, vec![([93, 184, 216, 34], 300)]);
        assert!(parse_reply(&p, 8).is_none(), "kimlik uymamalı");
    }

    #[test]
    fn cname_chain() {
        let p = reply(9, 0, "www.ornek.com", 3, |p| {
            let mut target = Vec::new();
            name(&mut target, "cdn.ornek.net");
            rr(p, &[0xC0, 12], TYPE_CNAME, 60, &target);
            let cdn_at = (p.len() - target.len()) as u8;
            let mut t2 = Vec::new();
            name(&mut t2, "edge.cdn.example");
            rr(p, &[0xC0, cdn_at], TYPE_CNAME, 60, &t2);
            let edge_at = (p.len() - t2.len()) as u8;
            rr(p, &[0xC0, edge_at], TYPE_A, 20, &[1, 2, 3, 4]);
        });
        let Some(Reply::Records(a)) = parse_reply(&p, 9) else { panic!() };
        assert_eq!(a.cnames.len(), 2);
        assert_eq!(a.canonical("WWW.ornek.com"), "edge.cdn.example");
        assert_eq!(a.a, vec![([1, 2, 3, 4], 20)]);
    }

    #[test]
    fn cname_only_reply() {
        let p = reply(3, 0, "a.ornek.com", 1, |p| {
            let mut t = Vec::new();
            name(&mut t, "b.ornek.com");
            rr(p, &[0xC0, 12], TYPE_CNAME, 60, &t);
        });
        let Some(Reply::Records(a)) = parse_reply(&p, 3) else { panic!() };
        assert!(a.a.is_empty());
        assert_eq!(a.canonical("a.ornek.com"), "b.ornek.com");
    }

    #[test]
    fn aaaa_record() {
        let v6 = [0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        let p = reply(5, 0, "v6.ornek.com", 1, |p| rr(p, &[0xC0, 12], TYPE_AAAA, 100, &v6));
        let Some(Reply::Records(a)) = parse_reply(&p, 5) else { panic!() };
        assert_eq!(a.aaaa, vec![(v6, 100)]);
        assert!(a.a.is_empty());
    }

    #[test]
    fn errors() {
        let p = reply(1, 3, "yok.ornek.com", 0, |_| {});
        assert_eq!(parse_reply(&p, 1), Some(Reply::NoName));
        let p = reply(1, 2, "x.com", 0, |_| {});
        assert_eq!(parse_reply(&p, 1), Some(Reply::Failure(2)));
        // Kısa / yanıt olmayan ileti yok sayılır.
        assert!(parse_reply(&[0; 5], 0).is_none());
        let mut q = build_query(1, "x.com", TYPE_A).unwrap();
        assert!(parse_reply(&q, 1).is_none());
        // Kesik yanıt: kayıt verisi eksik.
        q = reply(2, 0, "x.com", 1, |p| rr(p, &[0xC0, 12], TYPE_A, 1, &[1, 2, 3, 4]));
        q.truncate(q.len() - 2);
        assert!(parse_reply(&q, 2).is_none());
    }

    #[test]
    fn compression_loops_are_rejected() {
        // 12. bayttaki ad kendisine işaret ediyor.
        let mut p = vec![0, 1, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0];
        p.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1]);
        assert!(read_name(&p, 12).is_none());
        assert!(parse_reply(&p, 1).is_none());
    }

    #[test]
    fn read_name_lowercases() {
        let mut p = Vec::new();
        name(&mut p, "WwW.Larp.ORG");
        assert_eq!(read_name(&p, 0), Some(("www.larp.org".into(), p.len())));
    }
}

// ───────────────────────────── Sağlama toplamı ─────────────────────────────

mod checksum_tests {
    use super::checksum::*;

    #[test]
    fn rfc1071_example() {
        // RFC 1071 örneği: 00 01 f2 03 f4 f5 f6 f7 → toplam ddf2, tümleyen 220d
        assert_eq!(checksum(&[0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7]), 0x220d);
    }

    #[test]
    fn ip_header_verifies_to_zero() {
        let mut h = [0x45, 0, 0, 0x54, 0x12, 0x34, 0x40, 0, 64, 1, 0, 0, 10, 0, 2, 15, 10, 0, 2, 2];
        let c = checksum(&h);
        h[10..12].copy_from_slice(&c.to_be_bytes());
        assert_eq!(checksum(&h), 0);
    }

    #[test]
    fn odd_length_and_transport() {
        assert_eq!(checksum(&[0xFF]), !0xFF00);
        let mut seg = vec![0x30, 0x39, 0x00, 0x35, 0x00, 0x0B, 0, 0, b'a', b'b', b'c'];
        let c = transport_checksum([10, 0, 2, 15], [10, 0, 2, 3], 17, &seg);
        seg[6..8].copy_from_slice(&c.to_be_bytes());
        assert_eq!(transport_checksum([10, 0, 2, 15], [10, 0, 2, 3], 17, &seg), 0);
    }
}

// ───────────────────────────── FAT adları ─────────────────────────────

mod fat_tests {
    use super::fatname::*;

    fn sfn(s: &str) -> [u8; 11] {
        let mut a = [b' '; 11];
        a[..s.len()].copy_from_slice(s.as_bytes());
        a
    }

    #[test]
    fn exact_short_names() {
        assert_eq!(exact_short_name("README.TXT"), Some((sfn("README  TXT"), 0)));
        assert_eq!(exact_short_name("readme.txt"), Some((sfn("README  TXT"), 0x18)));
        assert_eq!(exact_short_name("Makefile"), None); // karışık harf → uzun ad
        assert_eq!(exact_short_name("cok_uzun_ad.txt"), None);
        assert_eq!(exact_short_name("a.b.c"), None);
        assert_eq!(exact_short_name(".gizli"), None);
        assert_eq!(exact_short_name("şeker.txt"), None);
        assert_eq!(exact_short_name("a+b.txt"), None);
    }

    #[test]
    fn generated_short_names_are_unique() {
        let a = generate_short_name("Uzun Dosya Adı.txt", &[]);
        assert_eq!(&a, b"UZUNDO~1TXT");
        let b = generate_short_name("Uzun Dosya Adı.txt", &[a]);
        assert_eq!(&b, b"UZUNDO~2TXT");
        let mut existing = Vec::new();
        for _ in 0..20 {
            let n = generate_short_name("benzer.isim.jpeg", &existing);
            assert!(!existing.contains(&n));
            existing.push(n);
        }
        assert_eq!(&generate_short_name(".bashrc", &[]), b"BASHRC~1   ");
    }

    #[test]
    fn short_name_round_trip() {
        let mut e = [0u8; 32];
        e[..11].copy_from_slice(b"README  TXT");
        assert_eq!(sfn_to_string(&e), "README.TXT");
        e[12] = 0x18;
        assert_eq!(sfn_to_string(&e), "readme.txt");
        e[..11].copy_from_slice(b"NOEXT      ");
        e[12] = 0;
        assert_eq!(sfn_to_string(&e), "NOEXT");
    }

    #[test]
    fn lfn_checksum_known_value() {
        // Microsoft FAT belirtimindeki algoritma; değer bağımsız hesaplandı.
        let mut sum = 0u8;
        for &c in b"FILENA~1TXT" {
            sum = ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(c);
        }
        assert_eq!(lfn_checksum(b"FILENA~1TXT"), sum);
        assert_ne!(lfn_checksum(b"FILENA~1TXT"), lfn_checksum(b"FILENA~2TXT"));
    }

    #[test]
    fn case_insensitive_unicode() {
        assert!(eq_ignore_case("Belge.TXT", "belge.txt"));
        assert!(eq_ignore_case("ÇALIŞMA", "çalişma"));
        assert!(!eq_ignore_case("a", "b"));
    }
}

// ───────────────────────────── Sayfalı dosya deposu ─────────────────────────────

mod paged_tests {
    use super::paged::{PAGE, PagedBuf};

    #[test]
    fn write_read_across_pages() {
        let mut b = PagedBuf::new();
        let data: Vec<u8> = (0..3 * PAGE + 123).map(|i| (i % 253) as u8).collect();
        b.write_at(0, &data).unwrap();
        assert_eq!(b.len(), data.len());
        let mut out = vec![0; data.len() + 50];
        assert_eq!(b.read_at(0, &mut out), data.len());
        assert_eq!(&out[..data.len()], &data[..]);
        // Sayfa sınırını aşan ortadan okuma
        let mut mid = vec![0; 100];
        assert_eq!(b.read_at(PAGE - 50, &mut mid), 100);
        assert_eq!(mid, data[PAGE - 50..PAGE + 50]);
        assert_eq!(b.read_at(data.len(), &mut mid), 0);
    }

    #[test]
    fn sparse_holes_read_zero_and_cost_nothing() {
        let mut b = PagedBuf::new();
        b.write_at(100 * PAGE + 10, b"son").unwrap();
        assert_eq!(b.len(), 100 * PAGE + 13);
        assert_eq!(b.resident_pages(), 1);
        let mut out = [0xAA; 16];
        assert_eq!(b.read_at(5 * PAGE, &mut out), 16);
        assert_eq!(out, [0; 16]);
    }

    #[test]
    fn truncate_then_grow_reads_zero() {
        let mut b = PagedBuf::new();
        b.write_at(0, &[7; 3 * PAGE]).unwrap();
        b.truncate(PAGE + 10);
        assert_eq!(b.resident_pages(), 2);
        b.truncate(3 * PAGE);
        let mut out = vec![1; 3 * PAGE];
        b.read_at(0, &mut out);
        assert!(out[..PAGE + 10].iter().all(|&x| x == 7));
        assert!(out[PAGE + 10..].iter().all(|&x| x == 0));
        b.clear();
        assert_eq!((b.len(), b.resident_pages()), (0, 0));
    }

    #[test]
    fn overwrite_in_place() {
        let mut b = PagedBuf::new();
        b.write_at(0, b"merhaba dunya").unwrap();
        b.write_at(8, b"larp!").unwrap();
        let mut out = [0; 13];
        b.read_at(0, &mut out);
        assert_eq!(&out, b"merhaba larp!");
    }

    /// Durağan tabanlı depo, aynı işlemlerin uygulandığı düz bir Vec ile hep aynı okunur.
    #[test]
    fn static_base_matches_plain_vec() {
        static BASE: [u8; 3 * PAGE + 77] = {
            let mut a = [0; 3 * PAGE + 77];
            let mut i = 0;
            while i < a.len() {
                a[i] = (i % 251) as u8 + 1;
                i += 1;
            }
            a
        };
        let mut seed = 1u64;
        let mut rnd = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for _ in 0..200 {
            let mut b = PagedBuf::from_static(&BASE);
            let mut v = BASE.to_vec();
            assert_eq!((b.len(), b.resident_pages()), (BASE.len(), 4));
            for step in 0..12 {
                if rnd(3) == 0 {
                    let n = rnd(6 * PAGE);
                    b.truncate(n);
                    v.resize(n, 0);
                } else {
                    let (off, n) = (rnd(5 * PAGE), rnd(PAGE + 200) + 1);
                    b.write_at(off, &vec![step as u8; n]).unwrap();
                    if v.len() < off + n {
                        v.resize(off + n, 0);
                    }
                    v[off..off + n].fill(step as u8);
                }
                let mut out = vec![0xEE; v.len()];
                assert_eq!(b.read_at(0, &mut out), v.len());
                assert!(out == v);
            }
        }
        assert!(BASE.iter().enumerate().all(|(i, &x)| x == (i % 251) as u8 + 1));
    }
}

// ───────────────────────────── Yollar ─────────────────────────────

#[test]
fn path_normalize() {
    use path::normalize;
    assert_eq!(normalize("/home/kullanici", "belgeler"), "/home/kullanici/belgeler");
    assert_eq!(normalize("/home/kullanici", "../x/./y//z/.."), "/home/x/y");
    assert_eq!(normalize("/a/b", "/etc/../bin"), "/bin");
    assert_eq!(normalize("/", "../../.."), "/");
    assert_eq!(normalize("/a", ""), "/a");
}

// ───────────────────────────── liblarp: matematik ─────────────────────────────

mod math_tests {
    use super::math;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() <= eps * b.abs().max(1.0)
    }

    #[test]
    fn against_std() {
        for i in -200..=200 {
            let x = i as f64 * 0.173;
            assert!(close(math::sin(x), x.sin(), 1e-9), "sin({x})");
            assert!(close(math::cos(x), x.cos(), 1e-9), "cos({x})");
            assert_eq!(math::floor(x), x.floor(), "floor({x})");
            if x > 0.0 {
                assert!(close(math::sqrt(x), x.sqrt(), 1e-12), "sqrt({x})");
                assert!(close(math::ln(x), x.ln(), 1e-9), "ln({x})");
            }
            if x.abs() < 30.0 {
                assert!(close(math::exp(x), x.exp(), 1e-9), "exp({x})");
            }
        }
        assert!(close(math::powf(2.0, 10.0), 1024.0, 1e-9));
        assert!(close(math::powf(9.0, 0.5), 3.0, 1e-9));
    }
}

// ───────────────────────────── liblarp: düzenli ifade ─────────────────────────────

mod regex_tests {
    use super::regex::Regex;

    fn find(p: &str, t: &str) -> Option<(usize, usize)> {
        Regex::new(p, false).unwrap().find(t)
    }

    #[test]
    fn basics() {
        assert_eq!(find("b+", "aabbbc"), Some((2, 5)));
        assert_eq!(find("^a.c$", "abc"), Some((0, 3)));
        assert_eq!(find("^a.c$", "abcd"), None);
        assert_eq!(find("colou?r", "my color"), Some((3, 8)));
        assert_eq!(find("\\d+", "v42x"), Some((1, 3)));
        assert_eq!(find("\\w+", "  ab_1 "), Some((2, 6)));
        assert!(Regex::new("[a-c]x", false).unwrap().is_match("zzbx"));
        assert!(!Regex::new("[^a-c]x", false).unwrap().is_match("bx"));
        assert!(Regex::new("kedi|köpek", false).unwrap().is_match("bir köpek"));
        assert!(Regex::new("LARP", true).unwrap().is_match("larp os"));
        assert!(Regex::new("a\\.b", false).unwrap().is_match("a.b"));
        assert!(!Regex::new("a\\.b", false).unwrap().is_match("axb"));
    }

    #[test]
    fn invalid_patterns() {
        assert!(Regex::new("[abc", false).is_err());
        assert!(Regex::new("(ab", false).is_err());
        assert!(Regex::new("a{3,1}", false).is_err());
        assert!(Regex::new("(a)\\2", false).is_err());
    }

    fn caps(re: &Regex, t: &str) -> Vec<Option<String>> {
        let chars: Vec<char> = t.chars().collect();
        re.captures_chars(&chars, 0).unwrap().iter().map(|c| c.map(|(s, e)| chars[s..e].iter().collect())).collect()
    }

    #[test]
    fn groups_alternation_repeats() {
        let re = Regex::new("(\\w+)@(\\w+)\\.(com|org)", false).unwrap();
        assert_eq!(caps(&re, "yaz: ali@larp.org!"), vec![Some("ali@larp.org".into()), Some("ali".into()), Some("larp".into()), Some("org".into())]);
        assert_eq!(find("a{2,3}", "caaaab"), Some((1, 4)));
        assert_eq!(find("a{2}", "a aa"), Some((2, 4)));
        assert_eq!(find("x(ab|cd)+y", "--xabcdaby--"), Some((2, 10)));
        assert_eq!(find("[[:digit:]]+", "v=2026"), Some((2, 6)));
        assert_eq!(find("\\bkedi\\b", "kediler kedi"), Some((8, 12)));
        assert_eq!(find("(.)\\1", "abccd"), Some((2, 4)));
        assert!(Regex::new("İSTANBUL", true).unwrap().is_match("istanbul"));
        assert!(Regex::new("LINUX", true).unwrap().is_match("linux"));
        // Tembel olmayan, en soldaki eşleşme; konumlar karakter sayısıyla
        assert_eq!(find("ş+", "aşşb"), Some((1, 3)));
    }

    #[test]
    fn basic_syntax() {
        let re = Regex::new_basic("\\(a\\+\\)-\\1", false).unwrap();
        assert!(re.is_match("xaa-aay"));
        assert!(!re.is_match("aa-b"));
        let re = Regex::new_basic("a+b?(c)", false).unwrap();
        assert!(re.is_match("a+b?(c)"));
        assert!(Regex::new_basic("ab\\{2\\}", false).unwrap().is_match("abb"));
        assert!(Regex::new_basic("x\\|y", false).unwrap().is_match("y"));
        assert!(Regex::new_basic("*a", false).unwrap().is_match("*a"));
    }

    #[test]
    fn no_blowup() {
        let long = "a".repeat(5000);
        let t = std::time::Instant::now();
        assert!(!Regex::new("(a+)+b", false).unwrap().is_match(&long));
        assert!(Regex::new("(a*)*", false).unwrap().is_match(&long));
        assert!(!Regex::new("(a|aa)*c", false).unwrap().is_match(&long));
        assert!(t.elapsed().as_secs() < 5, "çok yavaş: {:?}", t.elapsed());
    }
}
