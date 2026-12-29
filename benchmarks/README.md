# Línea base JSON

## Qué mide

Cada operación valida un documento completo, construye una representación navegable y la libera. Briz construye una cinta con offsets y difiere las conversiones. El benchmark solicita explícitamente escalar y AVX2. Si AVX2 no está disponible, el CSV identifica esa solicitud con `scalar-fallback`. simdjson crea un parser por operación y yyjson usa `YYJSON_READ_NOFLAG`. La lectura del archivo, la preparación del buffer con padding y la comprobación de los adaptadores ocurren fuera de la medición. Todos los casos reciben los mismos bytes.

El ejecutable nativo calienta y calibra cada caso hasta alcanzar la duración objetivo del lote. Por defecto mide 15 lotes y rota qué parser se ejecuta primero entre datasets. El tiempo por documento se calcula dividiendo la duración de cada lote por su número de documentos. El CSV informa la mediana y el p95 por rango de esos promedios, además de MiB/s derivados de la mediana.

## Corpus

- Tres arrays sintéticos de 1, 1 000 y 25 000 registros con claves repetidas entre objetos, UTF-8, strings escapadas, números y arrays pequeños. El generador escribe bytes UTF-8 deterministas.
- La muestra `twitter.json` del checkout fijado de simdjson. [Corpus upstream](https://github.com/simdjson/simdjson/blob/v3.12.3/jsonexamples/twitter.json)
- `long-strings.json` añade tramos largos de texto con UTF-8 y algunos escapes. Los cuatro casos históricos conservan sus bytes.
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

## Conformidad de Briz

Desde la raíz, con Git y Rust instalados:

```sh
git -c core.autocrlf=false clone https://github.com/nst/JSONTestSuite.git build/json-test-suite
git -C build/json-test-suite checkout --detach 1ef36fa01286573e846ac449e8683f8833c5b26a
cargo test -p ulp-json --test conformance json_test_suite -- --ignored --nocapture
```

Las dos rutas comparan los valores, intervalos y diagnósticos de los 318 archivos. Briz acepta los 95 casos válidos, rechaza los 188 inválidos y coincide en los 35 dependientes de la implementación (10 aceptados, 25 rechazados). [JSONTestSuite](https://github.com/nst/JSONTestSuite/tree/1ef36fa01286573e846ac449e8683f8833c5b26a)
