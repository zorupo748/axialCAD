# ADR 0003 — Escritor 3MF propio

- Estado: aceptado.
- Fecha: 2027-01-02.

## Contexto

La exportación para impresión 3D necesita 3MF (solo la especificación básica «Core»), que es un
paquete ZIP con tres partes XML. Hace falta escribir ZIP y XML; no hace falta leerlos.

## Opciones

| | Crate `zip` 9.10.1 + `quick-xml` | Contenedor y XML propios + `miniz_oxide` |
|---|---|---|
| Licencia | MIT | MIT, Zlib o Apache-2.0 |
| `unsafe` | `zip` contiene bloques `unsafe` | `miniz_oxide` declara `#![forbid(unsafe_code)]`; el código propio también lo prohíbe |
| wasm | Funciona | Funciona |
| Dependencias nuevas en el producto | Sí | Solo `miniz_oxide` en `cadcraft-brep` (`cadcraft-io` ya la usaba) |
| Código que mantener | Poco | Cabeceras ZIP, directorio central, CRC-32 y el XML (un archivo) |
| Salida determinista | Hay que configurarla | Directa: fecha fija y orden fijo |

## Decisión

Escritor propio en `crates/brep/src/threemf.rs`, junto al de STL. Solo escribe lo que usa:
sin ZIP64, cifrado, extensiones de fabricante ni perfiles de laminado. Los límites (10.000
objetos, 20 millones de triángulos, 4 GiB) se comprueban antes de escribir.

## Comprobación

- Ida y vuelta con un lector que no es el escritor: el crate `zip` y `quick-xml`, solo en tests
  (`dev-dependencies`).
- El esquema XSD de la especificación **no se copia al repositorio ni se usa en CI**: el
  repositorio `3MFConsortium/spec_core` publica una licencia BSD de 2 cláusulas, pero no se ha
  podido confirmar que cubra el esquema del apéndice B.1. Se puede validar a mano descargándolo
  fuera del árbol:

  ```sh
  xmllint --noout --schema core.xsd 3D/3dmodel.model
  ```

## Piezas que se encuentran (2027-01-02)

Cuando las piezas que se tocan o se solapan se dejan como están, cada grupo se escribe como un
solo `<object>` con una sola `<mesh>`: los triángulos de todas, sin compartir vértices entre
sólidos. El objeto solo lleva color si todos sus sólidos tienen el mismo. Las piezas sueltas y
las copias siguen compartiendo objetos.

Antes se usaban componentes de 3MF Core. Eran válidos (lib3mf, modo estricto), pero
PrusaSlicer 2.7.2 los abre como objetos sueltos y los separa al colocarlos solo: dos cubos de
10 mm que se tocan ocupaban 26 mm en vez de 20. Slic3r 1.3 sí los agrupaba. Con una sola malla,
PrusaSlicer 2.7.2 conserva la posición con y sin colocación automática, y los solapados ya no lo
cierran con `--dont-arrange` (probado por el arquitecto con archivos hechos a mano).
