# vmz-plugin-style

Rust **SCSS style engine** for VMZ, backed by Boost `compiler.style`. Default language for `<style>`
blocks when no `lang` is set.

|             |                                                        |
|-------------|--------------------------------------------------------|
| **Crate**   | `vmz-plugin-style`                                     |
| **Kind**    | library (statically linked into the default toolchain) |
| **Publish** | `false`                                                |

## Dependency rule

```text
vmz-plugin-style ──► vmz-compiler
vmz-plugin-style ──► compiler-style (Boost)
vmz-compiler     ──✗──► vmz-plugin-style   (forbidden)
```

Injection is via `ScssCompiler` handles on the compiler side—never a hard engine dependency inside `vmz-compiler`.

## Development

```bash
cargo test -p vmz-plugin-style
```
