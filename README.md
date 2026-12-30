# Briz

**Un parser JSON en Rust, sin dependencias externas.** Dale bytes de una API o de un archivo y recibe un documento validado. Puedes navegarlo con JSON Pointer, pedir el texto exacto de un número o señalar en qué byte se rompió la entrada.

Briz es el primer motor de ULP, un núcleo modular para construir parsers especializados.

## En un minuto

Con Rust 1.86 o posterior, añade Briz como dependencia Git de Cargo.

```toml
[dependencies]
ulp-json = { git = "https://github.com/Matias-314/briz-parser", branch = "main" }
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
- **Usa AVX2 en x86-64 y NEON en ARM64.** Briz detecta la capacidad del procesador al crear la sesión y usa el escáner escalar en los demás equipos. `Session::with_backend` permite elegir la ruta para comparar y depurar. La CI comprueba Windows x86-64, Linux x86-64 y Linux ARM64.
- **Ofrece un índice estructural opcional.** `parse_with_mode` y `Session::with_mode` admiten `ParseMode::Indexed`. La sesión puede reutilizar el almacenamiento del índice entre documentos.
- **Conserva el texto de los números.** Puedes leer el lexema exacto de cualquier número válido o pedir una conversión a entero o flotante finito.
- **Mantiene las claves duplicadas en orden.** `get` devuelve la primera y JSON Pointer informa de ambigüedad al referenciar una clave duplicada.
- **Reutiliza memoria.** Usa `Session` para conservar la capacidad de la cinta y de la pila entre documentos. Puedes ajustar los límites de entrada y profundidad con `Options`.

## Extraer un valor

`select` devuelve el texto original del valor indicado por JSON Pointer. Valida todo el documento y conserva los errores de la gramática y de la ruta sin construir la cinta de valores.

```rust
let input = br#"{"measurements":[1,2,3],"id":42}"#;
assert_eq!(ulp_json::select(input, "/measurements/2")?, Some("3"));
assert_eq!(ulp_json::select(input, "/missing")?, None);
# Ok::<(), ulp_json::SelectError>(())
```

## Leer NDJSON

```rust
use std::io::BufReader;
use ulp_json::{NdjsonReader, Options};

let bytes = b"{\"id\":1}\n{\"id\":2}\n";
let mut records = NdjsonReader::new(BufReader::new(&bytes[..]), Options::default());
let mut sum = 0;
while let Some(record) = records.next_record()? {
    sum += record.document.root().get("id").unwrap().as_u64().unwrap();
}
assert_eq!(sum, 3);
# Ok::<(), ulp_json::NdjsonError>(())
```

`Options::limits.max_bytes` limita el tamaño de cada registro. Cada documento presta su texto y cinta hasta el siguiente avance. Una línea malformada devuelve su número y offset, y el lector puede continuar con la siguiente.

## Leer JSON incremental

`JsonReader::new` lee valores JSON separados por espacios, incluso si ocupan varias líneas. `JsonReader::array` recorre un array de nivel superior y reutiliza el almacenamiento entre elementos. Agota el lector para comprobar el cierre del array y el fin de la entrada.

```rust
use std::io::BufReader;
use ulp_json::{JsonReader, Options};

let input = b"[\n  {\"id\": 1},\n  {\"id\": 2}\n]";
let mut reader = JsonReader::array(BufReader::new(&input[..]), Options::default());
while let Some(value) = reader.next_value()? {
    assert!(value.document.root().get("id").is_some());
}
# Ok::<(), ulp_json::StreamError>(())
```

`validate` comprueba un documento completo sin construir su cinta. En streaming, el límite de bytes se aplica a cada valor y los diagnósticos incluyen el offset absoluto de su comienzo.

## Deserializar con Serde

Habilita `features = ["serde"]` en la dependencia `ulp-json` para convertir a tipos que implementen `Deserialize`. La ruta predeterminada mantiene solo la dependencia interna de `ulp-core`.

```rust
use std::collections::BTreeMap;

let data: BTreeMap<&str, u64> = ulp_json::serde::from_slice(br#"{"id":42}"#)?;
assert_eq!(data["id"], 42);
# Ok::<(), ulp_json::serde::Error>(())
```

`serde::from_value` reutiliza cualquier valor ya validado, incluido un elemento de `JsonReader` o `NdjsonReader`. Los datos se pueden prestar de la entrada cuando su representación lo permite. La comprobación de la sintaxis precede a la conversión de tipos.

## Escribir y editar JSON

`write_compact` y `write_pretty` escriben un valor validado a cualquier `std::io::Write`. Conservan los lexemas de números y cadenas, además del orden de los miembros. La salida formateada usa dos espacios por nivel.

Usa `parse_owned` para obtener un árbol editable que vive independientemente de los bytes originales. Puedes editar un valor con `pointer_mut` o aplicar JSON Patch y JSON Merge Patch.

```rust
use ulp_json::{apply_merge_patch, apply_patch, parse_owned};

let mut value = parse_owned(br#"{"id":42,"draft":true}"#)?;
let patch = parse_owned(br#"[{"op":"replace","path":"/id","value":43}]"#)?;
let merge = parse_owned(br#"{"draft":null,"title":"Briz"}"#)?;
apply_patch(&mut value, &patch)?;
apply_merge_patch(&mut value, &merge)?;

let mut output = Vec::new();
value.write_compact(&mut output)?;
assert_eq!(output, br#"{"id":43,"title":"Briz"}"#);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Un parche fallido conserva el árbol original. Cuando un parche intenta editar una clave duplicada, devuelve un error de ambigüedad. Las operaciones `test` comparan números de manera exacta y objetos por clave.

## Pruebas y benchmarks

```sh
cargo test --workspace --locked
cargo test --workspace --locked --features serde
python benchmarks/run.py
```

La comparativa ejecuta las cuatro combinaciones de modo y backend sobre el mismo corpus. El modo directo sigue siendo el predeterminado y la tabla de resultados muestra cuándo compensa construir el índice. [Metodología, resultados y requisitos](benchmarks/README.md)

## Cómo está construido

`ulp-core` aporta el cursor de bytes, los intervalos, las posiciones y los límites. `ulp-json` contiene la gramática, el escáner, el índice estructural, la cinta de valores y el lector NDJSON. [Diseño de ULP](docs/core.md) · [Arquitecturas de referencia](docs/research.md)

[Licencia MIT](LICENSE)
