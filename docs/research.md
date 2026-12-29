# Arquitecturas de referencia

| Referencia | Enfoque | Consecuencia para ULP |
| --- | --- | --- |
| simdjson | Detecta posiciones estructurales y valida UTF-8 en una primera etapa vectorizada. El DOM consume el índice y construye un tape. On-Demand usa las posiciones estructurales y difiere trabajo según lo que consulta el consumidor. | Medir el coste del índice y la densidad estructural. Comparar DOM con DOM y consultas con iguales garantías de validación. [Artículo](https://arxiv.org/abs/1902.08318), [diseño On-Demand](https://github.com/simdjson/simdjson/blob/v3.12.3/doc/ondemand_design.md) |
| yyjson | Construye un DOM inmutable en C sin instrucciones SIMD explícitas y permite aportar un asignador propio. El modo predeterminado trabaja con entrada inmutable. | Su DOM sirve de referencia para medir el coste de un pipeline de dos pasadas. Las comparaciones con asignación reutilizada requieren un escenario aparte. [Repositorio y API](https://github.com/ibireme/yyjson/tree/0.12.0) |
| serde_json | El deserializador Rust consume valores mediante Serde y permite construir un `Value` o deserializar hacia un tipo concreto. | Añadir `Value` como referencia Rust y mantener la deserialización tipada como otra carga. [Deserializer](https://github.com/serde-rs/json/blob/master/src/de.rs) |
| html5ever | Separa tokenización y construcción de árbol. El consumidor del árbol implementa una interfaz que recibe las operaciones del algoritmo HTML. | Mantener el contexto de inserción y la recuperación al explorar extracción semántica. Los tokens aislados no representan por sí solos el árbol final. [Driver](https://github.com/servo/html5ever/blob/main/html5ever/src/driver.rs), [HTML Living Standard](https://html.spec.whatwg.org/multipage/parsing.html) |
| Oxc | Usa un AST en arena y una fase semántica posterior para resolver ámbitos y comprobaciones adicionales. | Medir sintaxis y semántica por separado. Validar la huella de memoria con módulos representativos. [Arquitectura del parser](https://oxc.rs/docs/learn/architecture/parser) |
| Rust CSV | Su lector admite registros de bytes y la reutilización de un mismo registro al avanzar. | Medir filas por segundo y memoria retenida con un lector pull, incluyendo campos citados y saltos de línea internos. [Lector](https://github.com/BurntSushi/rust-csv/blob/master/src/reader.rs) |

## Experimentos iniciales

1. **Memoria prestada.** Comparar el escalar que conserva rangos con una variante que materializa strings. Medir bytes asignados, asignaciones por documento, latencia y desempeño en documentos con pocos y muchos escapes.
2. **Índice estructural.** Comparar parsing escalar en una sola pasada con índice más validación, primero escalar y luego AVX2. Medir por tamaño y densidad de tokens, controlar que las variantes devuelvan el mismo resultado y registrar el coste de generar el índice por separado.
3. **Acceso selectivo.** Medir una ruta al principio, al final y ausente. Registrar cuánto trabajo se difiere y si el documento se valida íntegramente. Un error fuera de la ruta distingue semánticas que deben medirse por separado.
4. **Streaming de registros.** Probar NDJSON con registros cortos y largos, límites que crucen bloques y un consumidor lento. Medir latencia al primer registro, rendimiento sostenido y memoria máxima retenida con el mismo límite de profundidad.
