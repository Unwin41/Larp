//! WebSocket çerçeveleri (RFC 6455)

use crate::ws::*;

fn all(d: &mut Decoder) -> Vec<Message> {
    std::iter::from_fn(|| d.next().unwrap()).collect()
}

#[test]
fn rfc_ornekleri() {
    assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    let hello = Message::Text("Hello".into());
    assert_eq!(encode(&hello, None), [0x81, 5, 0x48, 0x65, 0x6c, 0x6c, 0x6f]);
    assert_eq!(encode(&hello, Some([0x37, 0xfa, 0x21, 0x3d])), [0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58]);
    // Araya ping giren parçalı ileti
    let mut d = Decoder::default();
    d.feed(&[0x01, 3, 0x48, 0x65, 0x6c, 0x89, 1, 7, 0x80, 2, 0x6c, 0x6f]);
    assert_eq!(all(&mut d), [Message::Ping(vec![7]), hello]);
}

#[test]
fn boylar_ve_bolunme() {
    let list: Vec<Message> = [0, 125, 126, 65535, 65536, 100_000].iter().map(|&n| Message::Binary((0..n).map(|i| (i % 251) as u8).collect())).collect();
    let bytes: Vec<u8> = list.iter().flat_map(|m| encode(m, None)).collect();
    for step in [1usize, 7, 4096, 1 << 20] {
        let step = if step == 1 { 3 } else { step };
        let (mut d, mut got) = (Decoder::default(), Vec::new());
        for c in bytes.chunks(step) {
            d.feed(c);
            got.extend(all(&mut d));
        }
        assert!(got == list, "{step}");
    }
}

#[test]
fn bozuklar() {
    let run = |b: &[u8]| {
        let mut d = Decoder::default();
        d.feed(b);
        loop {
            match d.next() {
                Ok(Some(_)) => {}
                r => return r,
            }
        }
    };
    assert_eq!(run(&[0x81, 0x80, 0, 0, 0, 0]), Err(PROTOCOL)); // maskeli sunucu
    assert_eq!(run(&[0xc1, 0]), Err(PROTOCOL)); // ayrılmış bit
    assert_eq!(run(&[0x83, 0]), Err(PROTOCOL)); // bilinmeyen tür
    assert_eq!(run(&[0x80, 0]), Err(PROTOCOL)); // başlamamış devam
    assert_eq!(run(&[0x01, 0, 0x81, 0]), Err(PROTOCOL)); // bitmeden yenisi
    assert_eq!(run(&[0x09, 0]), Err(PROTOCOL)); // parçalı ping
    assert_eq!(run(&[0x89, 126, 0, 126]), Err(PROTOCOL)); // uzun ping
    assert_eq!(run(&[0x81, 1, 0xff]), Err(BAD_DATA));
    assert_eq!(run(&[0x88, 1, 3]), Err(PROTOCOL));
    assert_eq!(run(&[0x88, 2, 3, 0xed]), Err(PROTOCOL)); // 1005 gönderilemez
    assert_eq!(run(&[0x82, 127, 0, 0, 0, 1, 0, 0, 0, 0]), Err(TOO_BIG));
    assert_eq!(run(&[0x81, 5, 1, 2]), Ok(None));
    // Uzun neden sığdırılır, harf bölünmez
    let b = encode(&Message::Close(3000, "ş".repeat(100)), None);
    assert_eq!(b[1], 124);
    let mut d = Decoder::default();
    d.feed(&b);
    assert_eq!(d.next(), Ok(Some(Message::Close(3000, "ş".repeat(61)))));
}
