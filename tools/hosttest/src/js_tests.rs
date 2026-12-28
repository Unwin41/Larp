//! JavaScript motorunun birim testleri: betiğin `print` çıktısı beklenenle
//! karşılaştırılır. Asıl kapsamlı ölçüm test262'dir (bkz. docs/javascript.md).

use std::{cell::RefCell, rc::Rc};

use js::{Args, Host, Res, Value, Vm};

struct Saat;

impl Host for Saat {
    fn now(&self) -> f64 {
        1_798_000_000_000.0
    }
    fn offset(&self, _: f64) -> f64 {
        180.0
    }
    fn random(&self) -> f64 {
        0.5
    }
}

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn print(vm: &mut Vm, a: &Args) -> Res<Value> {
    let mut l = Vec::new();
    for v in &a.args {
        l.push(vm.to_str(v)?.to_string());
    }
    OUT.with(|o| o.borrow_mut().push(l.join(" ")));
    Ok(Value::Undefined)
}

fn machine() -> Vm {
    let mut vm = Vm::new(Rc::new(Saat));
    let g = vm.global;
    vm.method(g, "print", 1, print);
    OUT.with(|o| o.borrow_mut().clear());
    vm
}

/// Çıktı satırları; yakalanmayan hata son satır olur
fn run(src: &str) -> String {
    let mut vm = machine();
    if let Err(e) = vm.eval("sinama.js", src) {
        let t = vm.describe_error(&e);
        OUT.with(|o| o.borrow_mut().push(t.lines().next().unwrap_or("").into()));
    }
    vm.run_jobs();
    OUT.with(|o| o.borrow().join("\n"))
}

macro_rules! js {
    ($($name:ident: $src:expr => $want:expr;)*) => {
        $(#[test] fn $name() { assert_eq!(run($src), $want); })*
    };
}

js! {
    siniflar: "class A{#x=1;static n=2;get x(){return this.#x} set x(v){this.#x=v} static{A.n++}} class B extends A{constructor(){super();this.x=5} get x(){return super.x+1} set x(v){super.x=v}} print(new B().x, A.n, new B() instanceof A)" => "6 3 true";
    desenler: "const {a,b:{c=4}={},...r}={a:1,d:2,e:3}; const [x,,y=9,...z]=[1,2,undefined,4,5]; print(a,c,JSON.stringify(r),x,y,z)" => "1 4 {\"d\":2,\"e\":3} 1 9 4,5";
    uretecler: "function*g(){const x=yield 1; try{yield x*2}finally{print('son')}} const i=g(); print(i.next().value,i.next(21).value); i.return(); print([...function*(){yield*[1,2]}()])" => "1 42\nson\n1,2";
    sozler: "async function f(){await null; print('b'); throw Error('x')} f().catch(e=>print(e.message)).finally(()=>print('c')); print('a'); Promise.all([1,Promise.resolve(2)]).then(v=>print(v))" => "a\nb\nx\n1,2\nc";
    async_gezgin: "(async()=>{for await(const x of (async function*(){yield 1; yield 2})()) print(x)})()" => "1\n2";
    with_deyimi: "const o={a:1,f(){return this===o}}; with(o){a=2; print(a,f(),typeof b)} print(o.a)" => "2 true undefined\n2";
    kapsam: "var f=[]; for(let i=0;i<3;i++) f.push(()=>i); print(f.map(g=>g())); try{x;let x}catch(e){print(e.name)}" => "0,1,2\nReferenceError";
    etiketler: "a: for(let i=0;i<3;i++) for(let j=0;j<3;j++){ if(j==1) continue a; if(i==2) break a; print(i,j)}" => "0 0\n1 0";
    sayilar: "print(0.1+0.2, 1e21, 1/3, -0, 5e-324, (25).toString(2), (0.5).toString(16), (1.005).toFixed(2), 1234.5678.toPrecision(6), parseInt('0x1f'), 0b101)" => "0.30000000000000004 1e+21 0.3333333333333333 0 5e-324 11001 0.8 1.00 1234.57 31 5";
    metinler: "print('aşk'.toUpperCase(),'İ'.toLowerCase().length,'a-b-c'.split('-'),'x'.padStart(3,'ab'),'abc'.at(-1),'😀'.length,[...'😀'].length,`${1+1}`)" => "AŞK 2 a,b,c abx c 2 1 2";
    ifadeler: "print('2026-12-28'.replace(/(?<y>\\d+)-(?<m>\\d+)-(\\d+)/,'$3/$<m>/$<y>'), /(?<=\\$)\\d+/.exec('a$42')[0], 'aXbX'.replaceAll('X',m=>m+m), /^\\p{Lu}/u.test('Şu'), [...'a1b22'.matchAll(/\\d+/g)].map(m=>m.index))" => "28/12/2026 42 aXXbXX true 1,3";
    tarihler: "const d=new Date(Date.UTC(2026,0,31,22)); print(d.getDate(), d.toISOString(), d.getTimezoneOffset(), new Date('2026-02-32T00:00:00Z').getTime(), Date.parse('2026-12-28'))" => "1 2026-01-31T22:00:00.000Z -180 NaN 1798416000000";
    yerel_bicim: "const d=new Date(Date.UTC(2026,11,28,18,5)); print(d.toLocaleDateString('tr-TR',{day:'numeric',month:'long',year:'numeric',weekday:'long'}),'|',d.toLocaleTimeString('tr'),'|',d.toLocaleDateString('en-US'),'|',(1234567.891).toLocaleString('tr'),'|',new Intl.NumberFormat('en',{style:'currency',currency:'USD'}).format(9.5))" => "28 Aralık 2026 Pazartesi | 21:05:00 | 12/28/2026 | 1.234.567,891 | $9.50";
    vekiller: "const p=new Proxy({},{get:(t,k)=>k,has:()=>true,deleteProperty:()=>true}); print(p.foo,'q' in p, delete p.z, Reflect.ownKeys({b:1,2:1,a:1,1:1}))" => "foo true true 1,2,b,a";
    kumeler: "const m=new Map([[NaN,1],['a',2]]); m.delete('a'); m.set('b',3); print(m.get(NaN),[...m.keys()],new Set([1,2,3]).intersection(new Set([2,3,4])).size, Object.groupBy([1,2,3],x=>x%2?'t':'c').t)" => "1 NaN,b 2 1,3";
    ikili: "const a=new Uint8Array([1,2,300]); const v=new DataView(a.buffer); print(a, v.getUint16(0), new Float32Array([1.1])[0], a.subarray(1).length, new Uint8ClampedArray([300])[0])" => "1,2,44 258 1.100000023841858 2 255";
    json: "print(JSON.stringify({a:[1,,undefined],d:new Date(0),n:NaN,t:{toJSON(){return 'x'}}},null,1).replace(/\\n */g,' '), JSON.parse('{\"a\":[1,2]}',(k,v)=>k==='0'?9:v).a)" => "{ \"a\": [ 1, null, null ], \"d\": \"1970-01-01T00:00:00.000Z\", \"n\": null, \"t\": \"x\" } 9,2";
    soz_dizimi_hatasi: "eval('let a; let a')" => "SyntaxError: identifier 'a' has already been declared";
    derin_ic_ice: "let s='1'; try{eval('('.repeat(5000)+s+')'.repeat(5000))}catch(e){print(e.name)} const f=()=>f(); try{f()}catch(e){print(e.name)}" => "SyntaxError\nRangeError";
}

/// Sonsuz döngü ev sahibince durdurulur; betik bunu yakalayamaz.
#[test]
fn durdurma() {
    struct Dur;
    impl Host for Dur {
        fn now(&self) -> f64 {
            0.0
        }
        fn offset(&self, _: f64) -> f64 {
            0.0
        }
        fn random(&self) -> f64 {
            0.0
        }
        fn interrupted(&self) -> bool {
            true
        }
    }
    let mut vm = Vm::new(Rc::new(Dur));
    assert!(vm.eval("s", "for(;;){try{for(;;);}catch(e){}}").is_err());
    assert!(vm.killed);
}

/// Bellek sınırı aşılınca betik durur.
#[test]
fn bellek_siniri() {
    let mut vm = machine();
    vm.limit = 16 << 20;
    assert!(vm.eval("s", "const a=[]; for(;;) a.push({x:[1,2,3]})").is_err());
    assert!(vm.killed);
}

/// Çöp toplayıcı ulaşılamayanı bırakır, ulaşılanı tutar.
#[test]
fn cop_toplama() {
    let mut vm = machine();
    vm.limit = 64 << 20;
    vm.eval("s", "const tut=[]; for(let i=0;i<3e5;i++){const o={i,k:{}}; o.k.o=o; if(i%1000==0) tut.push(o)} print(tut.length, tut[299].k.o.i)").unwrap();
    assert_eq!(OUT.with(|o| o.borrow().join("\n")), "300 299000");
}

/// Döngüsel modüller: işlevler modül çalışmadan önce kurulur.
#[test]
fn moduller() {
    let mut vm = machine();
    let a = vm.add_module("a", "import {b, tek} from 'b'; import * as ns from 'b'; export function cift(n){return n===0||tek(n-1)} print(b, cift(10), Object.keys(ns)); export default 5; export let c=1; c++;").unwrap();
    let b = vm.add_module("b", "import d, {cift, c} from 'a'; export const b='b'; export function tek(n){return n!==0&&cift(n-1)} export const oku=()=>[d,c];").unwrap();
    vm.modules[a].requests[0].1 = Some(b);
    for r in &mut vm.modules[a].requests {
        r.1 = Some(b);
    }
    for r in &mut vm.modules[b].requests {
        r.1 = Some(a);
    }
    assert!(vm.link_module(a).is_ok());
    vm.run_module(a);
    vm.run_jobs();
    assert_eq!(OUT.with(|o| o.borrow().join("\n")), "b true b,oku,tek");
}
