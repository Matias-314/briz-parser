# Diseño del núcleo ULP

## Requisitos

ULP debe admitir motores que se compilen y distribuyan por separado. Los primeros objetivos son Windows y Linux x86-64, validación conforme al formato, entradas prestadas cuando su vida útil lo permita y rendimiento medible contra implementaciones de referencia.

```mermaid
flowchart LR
    A[Bytes prestados o lector] --> B[Entrada y buffers]
    B --> C[Motor especializado]
    D[Escaneo escalar y despacho SIMD] --> C
    E[Memoria temporal reutilizable] --> C
    F[Spans, límites y diagnósticos] --> C
    C --> G[Tape o acceso selectivo JSON]
    C --> H[Eventos o registros]
    C --> I[DOM o AST específico del formato]
```

| Componente | Contrato inicial |
| --- | --- |
| Entrada | Recibe `&[u8]` y expone posiciones absolutas en bytes. Los motores deciden cómo validar o transcodificar la entrada. |
| Streaming | El adaptador alimenta bloques y distingue avance, falta de datos, fin y error. El estado gramatical y la definición de registro pertenecen al motor. La entrega pull limita los datos pendientes. |
| Memoria | La entrada prestada vive al menos tanto como el resultado que la referencia. La sesión posee los buffers temporales. El parser requiere un préstamo exclusivo de la sesión si un resultado referencia su almacenamiento. |
| Escaneo | Las primitivas compartidas buscan clases de bytes. El motor controla qué significa un candidato estructural según su gramática y el estado al final del bloque anterior. |
| SIMD | La implementación escalar define el resultado de referencia. La selección por CPU se hace fuera del bucle caliente. La variante vectorizada procesa únicamente bloques completos y delega la cola a la ruta escalar. |
| Diagnósticos | Un código, un intervalo de bytes semiabierto y, si corresponde, contexto del formato. Línea y columna se calculan cuando se solicitan. Los fallos por límites de recursos tienen códigos propios. |

### ADR 0001 · Núcleo compartido con motores especializados

**Estado** · Propuesta inicial.

Los crates de cada formato dependen del núcleo compartido y conservan su propia gramática y salida. El núcleo incorpora primitivas cuando un motor las necesita y sus contratos resultan reutilizables. La alternativa de un AST universal simplificaría algunas firmas a costa de perder propiedades de cada formato, como los estados de inserción de HTML o los registros prestados de CSV. Mantener toda la infraestructura en cada motor aceleraría la primera implementación a costa de duplicar buffers, diagnósticos y validación de los backends.

### ADR 0002 · JSON escalar como referencia de corrección

**Estado** · Propuesta inicial.

La primera versión funcional validará un documento completo con un parser escalar Rust. Una pila acotada controla el anidamiento. El resultado compacto conserva rangos a cadenas y números en la entrada original, con enlaces a los límites de los contenedores para recorrer subárboles. La decodificación de cadenas con escapes y la conversión numérica se harán bajo demanda. El parser igualmente comprueba la sintaxis de ambos durante la validación. Las cadenas sin escapes se podrán prestar directamente y los números grandes conservarán su representación textual aun cuando la conversión a un tipo concreto falle.

La política inicial conserva las claves duplicadas en orden de entrada. Las consultas JSON Pointer devolverán un error de ambigüedad si coinciden varias claves en el objeto consultado. El BOM inicial podrá aceptarse explícitamente, los sustitutos Unicode aislados se rechazan para garantizar resultados representables en UTF-8 y los límites configurables de tamaño y profundidad devuelven errores propios. Estas decisiones deben figurar en las pruebas de interoperabilidad. [RFC 8259](https://www.rfc-editor.org/rfc/rfc8259.html), [RFC 6901](https://www.rfc-editor.org/rfc/rfc6901.html)

Un DOM de objetos independientes simplificaría algunas operaciones a costa de más asignaciones. El índice estructural SIMD puede acelerar la clasificación a costa de otra pasada y almacenamiento para los offsets. Ambos costes se medirán antes de incorporar esa variante al camino normal. Se probarán específicamente la paridad de offsets entre backends, el cierre de cadenas y los escapes que cruzan límites de bloque.

### ADR 0003 · Límites y alcance de las salidas prestadas

**Estado** · Propuesta inicial.

El parsing de un slice completo presta rangos con la vida útil de la entrada. En streaming un evento puede prestar datos hasta el próximo avance y un consumidor puede copiarlo si necesita retenerlo. Un valor que cruza bloques requiere almacenamiento temporal sujeto a los límites de recursos. Una API que retuviera automáticamente todos los bloques permitiría prestar durante más tiempo y comprometería el consumo acotado. Las arenas por sesión y la reutilización de capacidad se evaluarán con contadores de asignación y pruebas con secuencias de tamaños variables.

## Fases y criterios de salida

| Fase | Criterio |
| --- | --- |
| Investigación | Una línea base reproducible sobre las mismas entradas, un estudio de las referencias y los contratos de este documento. |
| Núcleo y JSON escalar | Validación completa, rangos de entrada, acceso básico, errores localizados y corpus de conformidad separado del corpus de rendimiento. |
| JSON optimizado | AVX2 con fallback, equivalencia escalar/SIMD por pruebas diferenciales, fuzzing y resultados comparables en Windows y Linux. Medir luego el acceso selectivo y NDJSON como operaciones independientes. |
| Más formatos | CSV/TSV y TOML, luego XML y YAML. HTML podrá adelantarse para el navegador, seguido de CSS, JavaScript/TypeScript, Markdown, HTTP/URL y HLS/DASH. CBOR, MessagePack y Protobuf quedan como líneas de investigación. |
| Optimización global | Revisar costes de asignación, caché, retención y escalado. Evaluar NEON, AVX-512 y los prototipos Rattle con mejoras reproducibles. |

FFmpeg podrá consumir componentes del framework en una integración posterior. Sus demultiplexores y códecs pertenecen a su propio proyecto.

## Implementación escalar en Briz

El workspace contiene `ulp-core`, con `Input`, `Span`, `Location` y `Limits`, y `ulp-json`, que depende del núcleo. JSON valida un único documento UTF-8 desde un slice. Una pila explícita mantiene el estado gramatical incluso con profundidades configuradas por encima del límite predeterminado de 256 contenedores.

Cada entrada de la cinta ocupa 12 bytes. Guarda los offsets de inicio y fin y una tercera palabra para el límite del subárbol o la marca de escapes de una cadena. El tipo se deduce del primer byte del valor validado. Los offsets son de 32 bits y el parser valida el tamaño antes de estrecharlos. `parse` transfiere la cinta al documento. `Session::parse` la presta a cada documento y conserva la capacidad de la cinta y la pila para la llamada siguiente.

`Value::pointer` recorre un documento ya validado. La consulta evita materializar subárboles y, al igual que `get`, compara las claves escapadas por tramos. La iteración de miembros y la lectura de cadenas siguen devolviendo los valores decodificados.

## Selección durante la validación

`select` y `select_with_backend` usan la misma gramática que el parser completo. La salida selectiva lleva el avance del JSON Pointer en los marcos de anidamiento y guarda únicamente el intervalo del valor solicitado. El resultado presta un slice del documento original. Los errores JSON tienen prioridad incluso cuando aparecen después del valor seleccionado. Las claves ambiguas y las rutas ausentes siguen las reglas de `Value::pointer`.

Para arrays compactos, la validación puede aceptar bloques de pares de un dígito y una coma hasta alcanzar el índice consultado. El escáner de pares se detiene antes del primer par que no coincide. La máquina de estados sigue exigiendo un valor después de la última coma, de modo que el atajo no acepta comas finales ni omite diagnósticos. Las demás formas de número y separadores se procesan con las reglas generales.

## Escáner AVX2 de cadenas

`Session` resuelve una implementación al crearse. En x86-64, Rust comprueba que AVX2 se puede ejecutar antes de construir el escáner SIMD. El parser selecciona la implementación resuelta al comenzar el documento y la usa para localizar comillas, barras inversas y controles sin escapar. Cada bloque completo de 32 bytes produce una máscara, cuyo primer bit indica dónde debe retomar el parser. La cola parcial se escanea de forma escalar y las lecturas SIMD nunca salen del slice.

La gramática, los escapes, UTF-8, la cinta y los diagnósticos se mantienen en código compartido.

Las pruebas diferenciales comparan los valores, offsets y diagnósticos a ambos lados de los límites de bloque y sobre el corpus de conformidad. La CI exige detección AVX2 en Windows y Linux y vuelve a ejecutar las pruebas locales en Linux con una CPU Nehalem emulada para verificar el fallback.

La validación UTF-8 AVX2 empieza por una ruta para ASCII y secuencias de dos bytes. Si encuentra un carácter de tres o cuatro bytes, continúa desde el último límite de carácter con máscaras que verifican todos los rangos UTF-8, incluidos los límites de sustitutos, secuencias sobrelargas y U+10FFFF. El validador de Rust procesa la cola o el sufijo rechazado desde un límite de carácter para conservar los offsets exactos. La validación completa sigue precediendo al análisis gramatical. [RFC 3629](https://www.rfc-editor.org/rfc/rfc3629.html)

El escáner directo escalar examina palabras de ocho bytes para saltar tramos de cadenas. Cuando una palabra contiene un candidato, el escaneo byte a byte localiza el primero. El escáner AVX2 usa ese recorrido byte a byte en sus colas.

## Índice estructural

`ParseMode::Indexed` construye una secuencia ordenada de bloques después de comprobar el límite de entrada y UTF-8. Cada bloque no vacío contiene un offset base de 32 bits y una máscara de 32 bits. Registra delimitadores y comienzos de tokens fuera de cadenas, comillas de apertura y cierre, barras inversas y controles dentro de cadenas. El índice incluye candidatos de entradas malformadas para que el parser pueda emitir el mismo diagnóstico que en modo directo.

AVX2 clasifica bloques completos de 32 bytes. Un XOR de prefijos propaga el estado de cadena y una pasada por los eventos de comilla y barra resuelve los escapes. Los bloques interiores con bytes ordinarios se omiten después de consumir un posible escape pendiente. Entre bloques se conserva el estado de cadena, escape y token. La cola y el backend escalar comparten la transición byte a byte y pueden saltar tramos ordinarios dentro de cadenas.

Durante la validación, el cursor indexado consulta el primer bit activo a partir de la posición actual para saltar tramos de cadenas y espacios. Comprueba el byte actual antes de saltar espacios, ya que una palabra malformada puede interrumpirse en mitad de un token. Los números, literales, escapes y contenedores usan la misma máquina de estados que el modo directo. En una sesión indexada, la capacidad del vector se conserva hasta el siguiente documento. Las entradas ocupadas cuestan ocho bytes por bloque con candidatos.

## Selección de registros

`select` compara elementos consecutivos de un array con el último elemento validado y su separador. En objetos del array fuera de la ruta puede reutilizar un sufijo de miembros idéntico a la misma profundidad. Cuando el primer miembro es un entero sin signo, puede validar cada lexema nuevo y comparar los demás bytes con los del objeto anterior. Las comparaciones incluyen la puntuación y se detienen antes del índice solicitado o de la primera diferencia. La gramática compartida continúa desde ahí y conserva el diagnóstico de esa posición. Si las comparaciones dejan de encontrar coincidencias, Briz analiza los elementos siguientes y vuelve a intentar el reúso más adelante.

Con AVX2, `select` también aprende formatos a partir de objetos del mismo array ya validados. Las claves, la puntuación, los literales y los escapes conservan sus bytes exactos. En los números cambian los dígitos sin introducir ceros iniciales y en las cadenas puede cambiar el texto ordinario que precede al primer escape o a la comilla final. Briz valida UTF-8 antes de aplicar estos formatos. Una tabla acotada usa las posiciones de las comas para encontrar un candidato y comprueba todos sus bytes. Si se repite una secuencia de formatos, la comprueba por lotes sin saltarse el índice solicitado. Una discrepancia deja el cursor en el último límite validado para que la gramática pueda producir el diagnóstico exacto.

## NDJSON incremental

`NdjsonReader<R: BufRead>` entrega un documento por avance. Reutiliza el buffer de línea y la sesión del parser, y limita el contenido que copia a `max_bytes + 2` para admitir CRLF en el límite. Si una línea supera ese tamaño, descarta su resto por bloques hasta el siguiente LF. El lector y la cinta conservan su capacidad para usos posteriores.

Cada registro expone su línea física y su offset absoluto. Los diagnósticos JSON conservan su intervalo relativo al registro. El lector admite LF, CRLF y un último registro sin LF, omite líneas vacías y rechaza retornos de carro dentro de un registro. Un error de registro permite continuar. Un fallo de E/S termina el lector.

## JSON incremental y Serde

`JsonReader<R: BufRead>` delimita documentos separados por espacios o elementos de un array según el modo seleccionado. La delimitación conserva el estado de comillas, escapes y profundidad entre bloques de E/S. Cada valor se valida con la gramática compartida antes de exponerlo. El lector presta el documento hasta el siguiente avance y reutiliza el buffer y `Session`. Los errores terminan el lector y el fin de un array solo se confirma tras comprobar el cierre y el resto de la entrada. El límite de bytes se aplica al valor individual.

El módulo opcional `serde` convierte valores directamente desde la cinta. Las secuencias y los mapas avanzan por los offsets de sus subárboles, y los errores de conversión conservan el intervalo más específico disponible. La gramática y la validación del texto de entrada siguen en `ulp-json`.

## Escritura y edición

La escritura de valores prestados usa el texto que ya validó la gramática. El formateador conserva los lexemas y cambia solo los espacios fuera de cadenas. El árbol editable contiene cadenas decodificadas y conserva el texto de cada número. Su escritor recorre los contenedores con una pila y escapa las cadenas al emitirlas.

JSON Patch resuelve rutas con las mismas reglas de JSON Pointer que la cinta. Una operación individual valida su ruta antes de editar. Los lotes y `move` trabajan sobre una copia transaccional y publican el resultado al completar el parche. La operación `remove` sobre la raíz produce `null`. La comparación de `test` evalúa números decimales sin convertirlos a flotantes, y compara las claves de objetos sin depender del orden. JSON Merge Patch comprueba primero la ambigüedad de las claves que intervienen y después aplica la edición. Elimina miembros de objeto con valores `null` y reemplaza arrays como unidades.
