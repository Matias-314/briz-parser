# Briz

**Un parser JSON escalar en Rust, sin dependencias externas.** Dale bytes de una API o de un archivo y recibe un documento validado. Puedes navegarlo con JSON Pointer, pedir el texto exacto de un número o señalar en qué byte se rompió la entrada.

Briz es el primer motor de ULP, un núcleo modular para construir parsers especializados.

## En un minuto

Clona este repositorio y apunta una dependencia de tu proyecto a `parsers/json` dentro del checkout.

```toml
[dependencies]
ulp-json = { path = "../briz-parser/parsers/json" }
```

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = br#"{"repos":[{"name":"Briz","stars":9007199254740993}]}"#;
    let document = ulp_json::parse(input)?;
    let root = document.root();

    let name = root.pointer("/repos/0/name")?.unwrap();
    let stars = root.pointer("/repos/0/stars")?.unwrap();

    assert_eq!(name.as_str().unwrap(), "Briz");
    assert_eq!(stars.raw(), "9007199254740993");
    Ok(())
}
```

## Qué hace

- **Valida el documento completo.** Comprueba UTF-8, gramática, escapes y anidamiento. Los errores tienen un intervalo de bytes y pueden resolverse a línea y columna.
- **Presta cadenas sin escapes.** Una cinta de entradas con offsets de 32 bits apunta al texto original y permite saltar subárboles. Las cadenas con escapes se decodifican cuando se consultan.
- **Conserva el texto de los números.** Puedes leer el lexema exacto de cualquier número válido o pedir una conversión a entero o flotante finito.
- **Mantiene las claves duplicadas en orden.** `get` devuelve la primera y JSON Pointer informa de ambigüedad al referenciar una clave duplicada.
- **Reutiliza memoria.** Usa `Session` para conservar la capacidad de la cinta y de la pila entre documentos. Puedes ajustar los límites de entrada y profundidad con `Options`.

## Pruebas y benchmarks

```sh
cargo test --workspace --locked
python benchmarks/run.py
```

Briz aceptó los 95 casos válidos y rechazó los 188 inválidos del corpus JSONTestSuite. En Windows x86-64, el primer motor escalar alcanzó entre **163 y 390 MiB/s** en cuatro documentos, con resultados por entrada y referencia en el informe. [Metodología, resultados y requisitos](benchmarks/README.md)

## Cómo está construido

`ulp-core` aporta el cursor de bytes, los intervalos, las posiciones y los límites. `ulp-json` contiene la gramática y la cinta de valores. La implementación actual procesa documentos completos desde memoria. SIMD y streaming corresponden a fases posteriores. [Diseño de ULP](docs/core.md) · [Arquitecturas de referencia](docs/research.md)

[Licencia MIT](LICENSE)
