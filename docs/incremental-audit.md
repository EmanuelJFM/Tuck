# Auditoría de invalidación por dependencias · Tuck 0.6.0

Se usó una copia temporal de 178 archivos de opencode-extension-vsc en `29755ed646fff3ec2af8e8c09086dac078dadbc1`. Incluye JS, TS, C#, CSS, los cuatro tsconfig y .gitignore. Tuck indexó 177. El código de la extensión no se ejecutó y el repositorio original quedó intacto.

## Comparación con un índice nuevo

Con el cliente MCP de Python y tsgo en Linux, cada paso modifica la copia del paso anterior. Se inicia un proceso Tuck que reutiliza SQLite y otro con una base vacía sobre el mismo contenido. Se usa `tuck_status` para sincronizar, seguido de `tuck_graph` con `callers` sobre `startEngine`. Se comparan todos los enlaces semánticos guardados por ruta, símbolo, línea y columna de origen, sitio y destino. No se usan los identificadores internos de SQLite.

Los pares de cifras muestran primero el valor incremental y después el de la reconstrucción. La duración y el pico de memoria corresponden a la consulta después de la sincronización estática. El pico suma los RSS de Tuck y sus descendientes con muestras cada 20 ms. Puede omitir picos breves y contar memoria compartida varias veces. Una corrida por escenario, sin garantía de latencia.

| Paso | Cambio acumulativo | Consultas LSP | Tiempo (ms) | Pico (MiB) | Enlaces distintos |
|---:|---|---:|---:|---:|---:|
| 1 | Cambiar una llamada en workspace-files.test.ts | 17 / 879 | 161 / 2173 | 82.4 / 235.7 | 0 |
| 2 | Desplazar líneas en coordination.ts | 332 / 879 | 338 / 2152 | 102.3 / 234.6 | 0 |
| 3 | Eliminar coordination.ts | 316 / 863 | 355 / 2230 | 97.9 / 236.9 | 0 |
| 4 | Restaurar coordination.ts | 332 / 879 | 272 / 2498 | 94.0 / 233.5 | 0 |
| 5 | Desplazar líneas en protocol.ts | 792 / 879 | 1817 / 2732 | 212.0 / 235.1 | 0 |
| 6 | Editar tsconfig.json | 879 / 879 | 2672 / 2167 | 228.8 / 233.2 | 0 |

En el primer cambio desapareció un destino. El índice conservó 121 enlaces y 862 consultas previas. El archivo compartido `protocol.ts` tiene muchos consumidores y deja poco margen de reutilización. Un cambio en la configuración invalida todos los resultados por precaución. La coincidencia entre dos índices comprueba la actualización de caché, sin garantizar que cada arista coincida con el comportamiento en ejecución.

## Controles adicionales

1. En la muestra original, las 859 consultas de llamadas recuperaron 1069 de 1097 relaciones, con 28 ausencias, un destino adicional y cero errores MCP. Se mantienen las [discrepancias numeradas de 0.5](lsp-audit.md). La lista de herramientas sigue en 623 tokens con o200k_base. El ahorro de consultas locales LSP no mide los tokens de una tarea de agente.
2. La prueba automatizada `tests/lsp.py` cubre dos ramas independientes, un ciclo, una reexportación de tipos, cambios de destino, la eliminación y restauración de un módulo, respuestas negativas, configuración y declaraciones globales. Se probó con tsgo y typescript-language-server.
3. En una prueba adicional con 1027 llamadas se procesaron lotes de 1024 y 3. Eliminar la definición consultada mientras corría el servidor produjo `SYMBOL_NOT_FOUND` y el lote obsoleto no se guardó.
4. La migración de 0.5 conservó una nota vinculada a `src/shared/protocol.ts`. Se reindexaron 177 archivos en la primera sincronización y cero en la siguiente.

## Reproducción

Usa una copia de la muestra de fuentes indicada arriba, sin dependencias ni compilados. El script crea su propia copia de trabajo. Los comandos son para Bash en Linux.

```sh
cargo build --release --locked
python -m pip install 'mcp>=1.12,<2' psutil
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts @typescript/native-preview@7.0.0-dev.20260707.2
export PATH="$deps/node_modules/.bin:$PATH"
python tests/lsp.py target/release/tuck
python tests/audit_incremental.py target/release/tuck /ruta/a/muestra
```
