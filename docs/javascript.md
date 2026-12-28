# JavaScript

The graphical browser (`tarayici`) runs the scripts of web pages in an engine
written for Larp. Nothing is ported from another browser.

| Part | Where | What it does |
|---|---|---|
| Engine | `userspace/js` | Lexer, parser, compiler, virtual machine, garbage collector, built-in library |
| Bridge | `userspace/programs/src/bin/tarayici/betik` | DOM, events, timers, `fetch`, storage and script loading |
| Browser side | `userspace/programs/src/bin/tarayici/canli.rs` | Lends the page to its scripts and carries out what they ask for |

## Engine

Source text goes through `lexer.rs` and `parser.rs` to a syntax tree, and
`compiler.rs` turns the tree into bytecode for the stack machine in `vm.rs`.
There is no JIT. Property reads use inline caches keyed by object shape.

Objects live in a pool with a mark-and-sweep collector (`heap.rs`). The bridge
hooks into marking, so a DOM node and the JavaScript object that wraps it stay
alive together: a detached tree is freed only when no script can reach any of
its nodes.

The language covers ES2015 and most of what came after: classes with private
members, generators, async functions and iterators, modules with top-level
`await`, proxies, destructuring, optional chaining, and regular expressions
with named groups, lookbehind and Unicode properties. Parts of the library are
written in JavaScript themselves (`prelude.js`, `intl.js`).

Missing: `BigInt`, `SharedArrayBuffer` and `Atomics`, `Temporal`, WebAssembly,
and access to local variables from direct `eval`.

### Conformance

The engine is measured with [test262](https://github.com/tc39/test262), the
official suite. Tests for the missing features above and for proposals that
are not implemented are skipped and not counted.

| Section | Passed | Run | |
|---|---|---|---|
| `language` | 22,324 | 22,812 | 97.9% |
| `built-ins`, `annexB` | 16,493 | 17,277 | 95.5% |

## Bridge

`dom.js` implements the Web API classes on top of a small set of native
functions (`dugum.rs` for the tree, `yuzey.rs` for canvas, `gorunum.rs` for layout and styles,
`yukle.rs` for scripts and requests). It runs once for every page.

The browser and the bridge meet in one place, `Script::enter`. The browser
hands over the page, the script runs, and the page comes back together with a
list of commands: fetch this, go there, change the title, focus that field.
Only then does the browser act on them, so a script never re-enters browser
code. When a script reads a size or a computed style, the page is laid out on
the spot if it changed.

What works, among other things:

- Tree changes, `innerHTML`, selectors, templates, custom elements, ranges
- Events with capture and bubbling, keyboard, mouse, pointer, input and form events
- `fetch`, `XMLHttpRequest`, `Headers`, `FormData`, `Blob`, `URL`, with CORS checks
- `setTimeout`, `requestAnimationFrame`, mutation, resize and intersection observers
- `history`, `location`, `localStorage`, `sessionStorage`, `document.cookie`
- `element.animate()`, transition and animation events
- `<canvas>` with the full 2D context: paths, text, gradients, patterns, shadows,
  blend modes, pixel access, `Path2D`, `OffscreenCanvas` (no WebGL)
- `alert`, `confirm` and `prompt`, shown by a separate process while the script waits
- Classic, deferred, async and module scripts, dynamic `import()` and import maps

The host tests run React 18, Vue 3, Preact, Alpine, htmx, jQuery and D3 on this
bridge. Chart.js was tried in the browser itself.

Not supported: frames, shadow DOM, WebGL, workers, WebSocket, audio, video,
`contenteditable` editing.

## Limits and safety

- A script that runs for 8 seconds is stopped; after three stops the page's
  scripts are turned off.
- One page can use at most 384 MiB of JavaScript memory.
- Cookies marked `HttpOnly` are hidden from scripts.
- A page from the network cannot read local files. A local page can fetch only
  files in its own directory and below.
- Cross-origin responses are readable only when the server allows it.
- Local storage is kept per origin in `~/.gez/yerel`.

There is no process isolation between tabs, and the engine has not been audited.
Do not use this browser for sites where that matters.

## Trying things out

`F12` opens a console page that shows what scripts printed, with a box for
running an expression in the page.

`make unit` runs the engine and bridge tests on the host; the system test
`tarayıcı-betik` drives the real browser in QEMU.
