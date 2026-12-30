# Línea base JSON

## Qué mide

Cada operación valida un documento completo, construye una representación navegable y la libera. Briz construye una cinta con offsets y difiere las conversiones. El benchmark mide las rutas directas (`scalar`, `avx2`, `neon`) y las rutas con índice prefijadas por `index-`. La construcción del índice y su liberación forman parte de la medición. Cuando SIMD no está disponible, el CSV usa `scalar-fallback` o `index-scalar-fallback`. simdjson crea un parser por operación y yyjson usa `YYJSON_READ_NOFLAG`. La lectura del archivo, la preparación del buffer con padding y la comprobación de los adaptadores ocurren fuera de la medición. Todos los casos reciben los mismos bytes.

El ejecutable nativo calienta y calibra cada caso hasta alcanzar la duración objetivo del lote. Por defecto mide 15 lotes y rota qué parser se ejecuta primero entre datasets. El tiempo por documento se calcula dividiendo la duración de cada lote por su número de documentos. El CSV informa la mediana y el p95 por rango de esos promedios, además de MiB/s derivados de la mediana.

## Corpus

- Tres arrays sintéticos de 1, 1 000 y 25 000 registros con claves repetidas entre objetos, UTF-8, strings escapadas, números y arrays pequeños. El generador escribe bytes UTF-8 deterministas.
- La muestra `twitter.json` del checkout fijado de simdjson. [Corpus upstream](https://github.com/simdjson/simdjson/blob/v3.12.3/jsonexamples/twitter.json)
- `long-strings.json` añade tramos largos de texto con UTF-8 y algunos escapes. Los cuatro casos históricos conservan sus bytes.
- `latin-text.json` añade texto con secuencias UTF-8 de dos bytes frecuentes para medir la validación de ese caso.
- `cjk-emoji.json` combina texto chino, japonés y coreano con emoji y texto latino para medir secuencias UTF-8 de tres y cuatro bytes.
- Antes de medir, los adaptadores analizan un documento válido y rechazan una coma final, un segundo documento, un escape inválido y UTF-8 inválido.

## Reproducción

```sh
python benchmarks/run.py --check
python benchmarks/run.py --samples 15 --target-ms 40
```

Requisitos verificados en Windows · Git, Python 3.12, Rust 1.86 o posterior con el target `x86_64-pc-windows-gnu`, y Zig 0.15.2. El script verifica los commits de las dependencias y registra el SHA-256 de cada entrada y el entorno. Cargo compila el adaptador Rust en Release. Zig compila C y C++ con `-O3 -DNDEBUG`. En simdjson 3.12.3 se excluye el backend Ice Lake para compilar con el LLVM de Zig 0.15.2. El CSV registra el backend activo de simdjson.

| Métrica | Método |
| --- | --- |
| Latencia y caudal | Medir en modo Release, con el mismo corpus, comportamiento y ciclo de vida. Repetir en una máquina con carga controlada y conservar datos y entorno de cada ejecución. |
| Memoria y asignaciones | Añadir una pasada de perfilado independiente, con memoria máxima y media del proceso, y contadores de cantidad, bytes asignados y bytes vivos. Probar también la retención de capacidad en sesiones reutilizadas. |
| Ciclos e instrucciones por byte | Medir con contadores de hardware cuando estén disponibles. Dividir por el total de bytes efectivamente procesados por el caso. |
| Escalabilidad | Variar tamaños y medir NDJSON con varias cantidades de hilos. Registrar la latencia por registro y la memoria de las colas. |
| Corrección | Ejecutar corpus de conformidad, casos malformados y fuzzing diferencial antes de evaluar mejoras de ULP. Registrar políticas sobre Unicode, números y duplicados. |

Esta ejecución cubre latencia por lote y caudal en un solo hilo. El p95 corresponde al promedio de documentos dentro de cada lote. Memoria, asignaciones, ciclos, instrucciones, escalado, reutilización de parsers y acceso selectivo quedan pendientes de medición.

## Primera ejecución

Windows 11 10.0.26300, Intel Core i5-1235U x86-64, Zig 0.15.2, 15 lotes y calibración de 40 ms. simdjson 3.12.3 seleccionó `haswell` y yyjson 0.12.0 usó la configuración predeterminada.

| Dataset | Bytes | simdjson (MiB/s) | yyjson (MiB/s) |
| --- | ---: | ---: | ---: |
| 1 registro | 128 | 323,35 | 797,76 |
| 1 000 registros | 136 706 | 488,29 | 540,36 |
| 25 000 registros | 3 580 706 | 740,40 | 694,52 |
| `twitter.json` | 631 515 | 1 369,30 | 1 103,84 |

## Comparativa con Briz escalar

Mismo equipo y configuración de lotes, con Rust 1.86.0 y el adaptador nativo enlazado al mismo ejecutable. Es una ejecución independiente de la línea base anterior.

| Dataset | Briz (MiB/s) | simdjson (MiB/s) | yyjson (MiB/s) |
| --- | ---: | ---: | ---: |
| 1 registro | 163,14 | 160,73 | 380,76 |
| 1 000 registros | 252,56 | 380,17 | 587,83 |
| 25 000 registros | 179,21 | 293,85 | 269,44 |
| `twitter.json` | 389,97 | 555,93 | 505,83 |

Las latencias por lote, los hashes del corpus y el entorno de cada ejecución se guardan en `build/benchmarks/json-dom.csv` y `build/benchmarks/environment.json`.

## Comparativa escalar y AVX2 en Windows

Windows 11 x86-64, Intel Core i5-1235U, Rust 1.86.0 y Zig 0.15.2. Las cuatro implementaciones se midieron en el mismo ejecutable con 15 lotes y calibración de 40 ms.

| Dataset | Briz escalar (MiB/s) | Briz AVX2 (MiB/s) | Factor AVX2 | simdjson (MiB/s) | yyjson (MiB/s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 registro | 314,53 | 334,51 | 1,06× | 379,87 | 847,69 |
| 1 000 registros | 672,10 | 721,43 | 1,07× | 882,14 | 1 160,19 |
| 25 000 registros | 419,02 | 445,07 | 1,06× | 798,36 | 651,78 |
| `twitter.json` | 788,41 | 1 169,94 | 1,48× | 1 224,08 | 1 107,08 |
| `long-strings.json` | 1 068,57 | 3 007,86 | 2,81× | 1 870,23 | 1 214,67 |

## Comparativa escalar y AVX2 en Linux

Runner Ubuntu 24.04 x86-64 de GitHub Actions, 2 CPU lógicas, Rust 1.86.0 y Zig 0.15.2. El corpus tiene los mismos tamaños y SHA-256 que en Windows. Cada comparación usa el mismo runner, con 15 lotes y calibración de 40 ms. [Ejecución y artefactos](https://github.com/matiasbalmoriz-commits/briz-parser/actions/runs/52544695142)

| Dataset | Briz escalar (MiB/s) | Briz AVX2 (MiB/s) | Factor AVX2 | simdjson (MiB/s) | yyjson (MiB/s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 registro | 322,45 | 341,61 | 1,06× | 550,99 | 1 111,45 |
| 1 000 registros | 560,24 | 574,91 | 1,03× | 1 365,78 | 1 478,31 |
| 25 000 registros | 576,65 | 596,89 | 1,04× | 1 360,57 | 1 434,77 |
| `twitter.json` | 757,36 | 1 028,23 | 1,36× | 2 993,48 | 2 413,29 |
| `long-strings.json` | 1 008,23 | 3 467,93 | 3,44× | 5 408,16 | 2 475,76 |

## Índice estructural frente al parser directo

Caudal en MiB/s. Cada comparación incluye la construcción del índice y la validación completa en una sola operación. Los cinco archivos coincidieron por tamaño y SHA-256 entre plataformas. Rust 1.86.0, Zig 0.15.2, 15 lotes y calibración de 40 ms.

**Windows 11 x86-64, Intel Core i5-1235U.** Resultados de la segunda ejecución local. En ambas ejecuciones el índice AVX2 quedó por debajo del modo directo AVX2 en los cinco archivos.

| Dataset | Directo escalar | Directo AVX2 | Índice escalar | Índice AVX2 | Índice AVX2 / directo AVX2 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 registro | 199,80 | 210,50 | 102,32 | 124,56 | 0,59× |
| 1 000 registros | 379,73 | 475,81 | 185,32 | 369,28 | 0,78× |
| 25 000 registros | 270,53 | 270,27 | 149,84 | 196,93 | 0,73× |
| `twitter.json` | 556,84 | 586,73 | 169,69 | 384,57 | 0,66× |
| `long-strings.json` | 452,21 | 1 515,00 | 397,94 | 1 086,86 | 0,72× |

**Ubuntu 24.04 x86-64, runner de GitHub Actions.** [Ejecución y resultados completos](https://github.com/matiasbalmoriz-commits/briz-parser/actions/runs/52547205540)

| Dataset | Directo escalar | Directo AVX2 | Índice escalar | Índice AVX2 | Índice AVX2 / directo AVX2 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 registro | 547,38 | 552,08 | 311,49 | 368,59 | 0,67× |
| 1 000 registros | 873,12 | 813,07 | 539,40 | 757,96 | 0,93× |
| 25 000 registros | 916,38 | 854,35 | 533,85 | 787,88 | 0,92× |
| `twitter.json` | 1 483,50 | 1 797,58 | 604,57 | 1 388,68 | 0,77× |
| `long-strings.json` | 2 183,58 | 6 879,60 | 1 161,66 | 4 028,85 | 0,59× |

AVX2 aceleró el modo indexado frente a su variante escalar en los cinco archivos de la comparativa de cada plataforma. El modo directo AVX2 siguió ganando al indexado AVX2 en la misma operación, así que `ParseMode::Indexed` es optativo. La CI ejecutó la paridad en Windows y Linux y repitió el corpus en Linux con QEMU Nehalem para exigir el fallback sin AVX2.

## Índice compacto

Comparé el commit `436aa1a` y el índice compacto en Windows 11 con un Intel Core i5-1235U y Rust 1.86.0 en Release. Las dos bibliotecas hicieron el mismo parseo completo dentro de un solo proceso fijado a una CPU lógica. Cada razón es la mediana de 13 pares alternados, con lotes calibrados para durar al menos 25 ms en la versión anterior. Los bytes corresponden al contenido ocupado por las entradas del índice, excluyendo capacidad sobrante, cinta y memoria del asignador.

| Dataset | Índice anterior (bytes) | Índice compacto (bytes) | Factor escalar | Factor AVX2 |
| --- | ---: | ---: | ---: | ---: |
| 1 registro | 152 | 32 | 1,29× | 1,55× |
| 1 000 registros | 148 004 | 34 184 | 1,23× | 1,14× |
| 25 000 registros | 3 700 004 | 895 184 | 1,31× | 1,29× |
| `twitter.json` | 298 368 | 132 392 | 0,91× | 1,32× |
| `long-strings.json` | 6 148 | 2 824 | 1,50× | 1,40× |

El índice compacto redujo los bytes ocupados entre un 54 % y un 79 % en este corpus. El caso escalar de `twitter.json` perdió aproximadamente un 9,5 % de caudal. El modo directo se usó como control y sigue siendo el predeterminado.

## Cinta de 12 bytes, validación UTF-8 y consultas

Comparación acumulada frente a `436aa1a`, con Rust 1.86.0 en Windows x86-64 sobre el i5-1235U. Las dos bibliotecas ejecutaron el parseo completo en un mismo proceso fijado a una CPU lógica. Se alternó el orden durante 13 pares por caso con lotes calibrados a 25 ms como mínimo para la versión anterior. Los factores son medianas por par.

| Dataset | Directo escalar | Directo AVX2 | Índice escalar | Índice AVX2 |
| --- | ---: | ---: | ---: | ---: |
| 1 registro | 0,91× | 1,11× | 1,70× | 1,65× |
| 1 000 registros | 1,06× | 1,10× | 1,12× | 1,24× |
| 25 000 registros | 1,08× | 1,05× | 1,44× | 1,18× |
| `twitter.json` | 1,27× | 1,37× | 0,93× | 1,37× |
| `long-strings.json` | 1,91× | 5,19× | 1,52× | 5,83× |
| `latin-text.json` | 1,07× | 10,62× | 1,50× | 11,62× |

El recorrido de 1 000 registros con 200 búsquedas por lote obtuvo **2,67×** cuando las claves consultadas se representaban con escapes Unicode. La suma de los valores consultados coincidió. El mismo recorrido con las claves originales obtuvo 0,96×. Las corridas individuales variaron, especialmente en las entradas pequeñas. La ganancia de más de 2× se observó en las cargas de texto o escapes, y las tablas también muestran los casos que quedaron por debajo de la versión anterior.

La cinta pasó de 16 a 12 bytes por entrada, un 25 % menos por valor. Este dato mide la representación de cada entrada. El consumo total del proceso incluye capacidad reservada, índice y entrada.

## Unicode de tres y cuatro bytes

Comparativa incremental frente a `78b071f` en el mismo proceso fijado a una CPU lógica, con Rust 1.86.0 en Release y 13 pares alternados por caso. Las cifras miden el parseo completo.

| Dataset | Directo AVX2 | Índice AVX2 |
| --- | ---: | ---: |
| `twitter.json` | 1,22× | 1,10× |
| `long-strings.json` | 1,01× | 0,97× |
| `latin-text.json` | 0,99× | 0,99× |
| `cjk-emoji.json` | 3,80× | 3,73× |

Los registros sintéticos quedaron entre 1,01× y 1,03× de la referencia en esta serie.

## NDJSON

```sh
cargo run --locked --release -p ulp-json --example ndjson_throughput
```

El microbenchmark lee 100 000 registros desde memoria con el mismo `BufReader` y verifica la misma suma de IDs. Compara `read_until` y un documento nuevo por línea con el lector que reutiliza la sesión. En dos ejecuciones alternadas en Windows x86-64, la mediana de 13 lotes dio 158–163 MiB/s para la referencia y 259–265 MiB/s para NDJSON, alrededor de 1,63×. La primera lectura quedó entre 0,5 y 1,3 µs en ambos casos. Las cifras no incluyen E/S de disco.

La comparación que también reutiliza `Session` dio 269,89 MiB/s para `read_until + Session` y 254,98 MiB/s para `NdjsonReader` en Windows. En la misma corrida, `read_until + parse` alcanzó 135,35 MiB/s. La mayor parte de la ganancia proviene de reutilizar la sesión. El lector ofrece límites por registro, ubicación de errores y recuperación de líneas inválidas.

Para medir también el lector JSON general y la deserialización opcional, ejecuta `cargo run --locked --release -p ulp-json --features serde --example ndjson_throughput`. El modo secuencia usa los mismos bytes que NDJSON y comprueba la misma suma de IDs. La variante con Serde extrae el ID como un struct. Para el caso array, el ejemplo compara construir una cinta para todo el documento con validar y entregar un elemento por vez.

| Operación | Windows x86-64 (MiB/s) | Linux x86-64 (MiB/s) |
| --- | ---: | ---: |
| `NdjsonReader` | 436,68 | 301,02 |
| `JsonReader`, secuencia | 339,01 | 243,80 |
| `JsonReader`, secuencia con Serde | 290,41 | 196,23 |
| `JsonReader`, array incremental | 331,71 | 243,44 |
| Array con cinta completa | 430,92 | 465,75 |

Medianas de 13 lotes por operación. Ambos sistemas ejecutaron también los benchmarks de selección y DOM con los parsers de referencia de la suite. [CI de Serde y streaming](https://github.com/Matias-314/briz-parser/actions/runs/52789138268)

## Extracción selectiva

```sh
cargo run --locked --release -p ulp-json --example selective_throughput
```

La comparación usa `parse` + `pointer` y `select`, con el mismo backend y la misma validación del documento completo. En cada caso alterna el orden de 13 pares de lotes y comprueba que se devuelve el mismo valor.

El ejemplo conserva la carga original de registros mixtos, que repite el mismo objeto. Añade dos cargas de 35 000 registros. La primera cambia el `id` de cada objeto y conserva los demás miembros. La segunda cambia también los booleanos, algunos números y el texto. Las tres consultan el primer registro, el último y un índice ausente.

Cada intervalo abarca las medianas de las consultas al primer valor, al último y a un índice ausente. La fila escalar mide la consulta al último valor. La CI ejecuta el mismo ejemplo con la revisión `e010e30` y la revisión optimizada en cada equipo. [Ejecución de Windows y Linux](https://github.com/Matias-314/briz-parser/actions/runs/52782268798)

| Carga | Backend | Windows x86-64 | Linux x86-64 |
| --- | --- | ---: | ---: |
| Un millón de puntuaciones de un dígito | AVX2 | 111,61–131,62× | 104,67–155,51× |
| Un millón de puntuaciones de un dígito | Escalar | 29,77× | 28,38× |
| Registros mixtos idénticos (benchmark original) | AVX2 | 24,08–25,88× | 40,26–44,45× |
| Registros con distinto `id` | AVX2 | 12,73–13,88× | 19,50–20,06× |
| Registros que cambian en varios campos | AVX2 | 23,09–25,70× | 23,51–23,77× |

En la carga con varios campos cambiantes, la mediana de `select` pasó de 433–435 a 8 825–9 288 MiB/s en Windows y de 513–523 a 13 587–13 968 MiB/s en Linux. Estos factores dependen de que los registros compartan formatos. La gramática general procesa cualquier registro que no coincida.

## Conformidad de Briz

Desde la raíz, con Git y Rust instalados:

```sh
git -c core.autocrlf=false clone https://github.com/nst/JSONTestSuite.git build/json-test-suite
git -C build/json-test-suite checkout --detach 1ef36fa01286573e846ac449e8683f8833c5b26a
cargo test -p ulp-json --test conformance json_test_suite -- --ignored --nocapture
```

Las cuatro rutas comparan los valores, intervalos y diagnósticos de los 318 archivos. Briz acepta los 95 casos válidos, rechaza los 188 inválidos y coincide en los 35 dependientes de la implementación (10 aceptados, 25 rechazados). [JSONTestSuite](https://github.com/nst/JSONTestSuite/tree/1ef36fa01286573e846ac449e8683f8833c5b26a)

## Escritura y parches

`cargo run --locked --release -p ulp-json --example write_patch_throughput` mide escritura compacta y formateada sobre un documento de 25 000 registros. Cada ruta comprueba la salida exacta de su formato. El caudal usa el tamaño del documento de entrada. El benchmark compara ediciones de metadatos con una operación JSON Patch, un Merge Patch y un lote de dos operaciones JSON Patch que incluye el coste de la copia transaccional.

| Operación | Windows x86-64 | Linux x86-64 |
| --- | ---: | ---: |
| Compacta desde la cinta | 604,42 MiB/s | 880,79 MiB/s |
| Formateada desde la cinta | 412,72 MiB/s | 561,21 MiB/s |
| Compacta desde el árbol editable | 317,79 MiB/s | 859,94 MiB/s |
| Formateada desde el árbol editable | 279,77 MiB/s | 706,93 MiB/s |
| JSON Patch, una operación | 0,195 µs | 0,081 µs |
| JSON Merge Patch | 0,101 µs | 0,039 µs |
| JSON Patch, lote de dos operaciones | 25,33 ms | 5,94 ms |

Medianas de 13 lotes. Ambos sistemas ejecutaron también la suite de benchmarks de DOM, selección y streaming, 318 casos de JSONTestSuite y 108 casos habilitados de JSON Patch. [CI de escritura y parches](https://github.com/Matias-314/briz-parser/actions/runs/52792808386)

## Perfil del parser y del coste de crear la cinta

`cargo run --locked --release -p ulp-json --example parser_throughput` mide parseo con cinta nueva, reutilización mediante `Session`, validación y selección de la raíz. Usa los datasets que genera `benchmarks/run.py`. La CI de la rama de optimización ejecuta el perfil, el benchmark de streaming y el de escritura con la revisión `fc074ef` y con la revisión actual en cada runner. Así se puede distinguir el coste del ciclo de vida de la cinta de la validación y de la consulta.

La ruta directa usa el cursor de bytes al procesar cada token. Las cadenas cortas se resuelven en una palabra, los números avanzan el cursor una vez por lexema y los documentos densos reciben una estimación acotada de la capacidad inicial de la cinta. simdjson clasifica bytes por bloques antes de construir su cinta. El benchmark nativo permite comparar el efecto del diseño de cada parser y del formato de entrada. [Arquitectura de simdjson](https://arxiv.org/abs/1902.08318)

El benchmark actualizado también mide el lote de JSON Patch con un registro de deshacer, que guarda los valores desplazados y evita copiar las partes del árbol ajenas a la edición.
