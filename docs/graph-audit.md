# Plan de corrección del grafo · Tuck 0.3

La referencia es Tuck 0.2.0 y el código de opencode-extension-vsc en 29755ed. Se conserva la numeración original. Los hallazgos 2 y 3 comparten causa, al igual que 4 y 5.

| Fase | Hallazgos | Criterio de aceptación |
|---|---|---|
| 1. Resolver rutas | 6, 9, 10 | Rutas equivalentes y directorios con index dan las mismas relaciones. Distinguir una consulta vacía de una ruta inválida, ausente, excluida o sin soporte. |
| 2. Proteger respuestas | 4, 5 | Respetar el límite de bytes, entregar registros enteros e indicar cuántos faltan. Recorrer más de 256 relaciones sin saltos ni duplicados. |
| 3. Corregir relaciones | 1, 2, 3, 7, 8 | Separar tipos privados, indexar servicios sin abrir configuraciones sensibles, mostrar declaraciones y recursos estáticos con su categoría. |
| 4. Verificar | 1–10 | Ejecutar regresiones por CLI y MCP, migrar una base 0.2 con notas y repetir las consultas originales. Comparar las importaciones del proyecto con TypeScript. |

Los ejemplos de prueba son sintéticos. El código de la extensión se utiliza en un directorio separado y no se distribuye con Tuck.

## Resultado de la repetición

La muestra contiene 178 archivos de la misma revisión, entre ellos los 38 archivos C# y 135 archivos JS, TS y CSS. El índice pasó de 173 a 177 archivos. El restante es .gitignore. Es una muestra de fuentes y configuraciones, no una compilación de la extensión.

| N.º | Consulta o prueba | Resultado con 0.3 |
|---|---|---|
| 1 | EditorIntegrationTests.cs y SidecarHostTests.cs | Desaparecieron ambos enlaces falsos por FakeClientFactory. |
| 2 | SecretStorageService.cs | Tres consumidores, incluidos OpenCodePackage y EditorIntegrationTests. |
| 3 | OpenCodePackage.cs | 20 dependencias salientes, incluidas SecretStorageService y DpapiSecretCipher. |
| 4 | src/shared/protocol.ts, budget 40 | La primera página devuelve dos rutas completas. |
| 5 | Mismo archivo, budget 32 | Una ruta, 62 pendientes. Las dos series paginadas recuperan los 63 consumidores únicos, en orden. |
| 6 | ./src/shared/protocol.ts | Resultado idéntico a la ruta sin prefijo. |
| 7 | scripts/build-vs-common.d.mts | Ocho consumidores de tipos, manteniendo los enlaces de ejecución al .mjs. |
| 8 | tests/status-screens-browser.test.ts | Aparecen el punto de entrada main.tsx y el recurso styles.css junto al módulo protocol.ts. |
| 9 | Archivo inexistente, aislado, excluido o sin soporte | NOT_FOUND, NO_EDGES, EXCLUDED y UNSUPPORTED respectivamente. |
| 10 | src/host/engine | Las mismas cinco dependencias y tres consumidores que index.ts. |

TypeScript 5.9.3 en modo Bundler detectó 338 referencias relativas que se reducen a 282 relaciones únicas. Tuck devolvió todas en ambos sentidos. Registró además 27 enlaces salientes fuera de esa referencia, 8 a módulos de ejecución junto a sus declaraciones, 10 a puntos de entrada y 9 a recursos. La comprobación C# verificó la relación inversa para 110 enlaces y revisó los casos 1–3. No se comparó con Roslyn.

La prueba de migración creó un índice con 0.2 y una decisión vinculada a protocol.ts. El primer acceso con 0.3 reconstruyó 177 archivos. El segundo no reindexó ninguno y la nota seguía vigente.

## Repetir las comprobaciones

La batería normal no necesita el código de la extensión. Para la comparación opcional prepara una copia de fuentes sin dependencias instaladas, compilados ni archivos ajenos. El script usa un directorio de datos temporal y no ejecuta el código de la muestra. Los comandos siguientes son para Bash con Node 22 o posterior.

```sh
cargo build --release --locked
python tests/smoke.py target/release/tuck
# Requiere el paquete Python mcp
python tests/client.py target/release/tuck
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts typescript@5.9.3
NODE_PATH="$deps/node_modules" node tests/compare-graph.cjs target/release/tuck /ruta/muestra
```

El comparador informa de referencias sin resolver, relaciones faltantes y enlaces adicionales. No tolera referencias sin resolver ni faltantes. Los enlaces adicionales deben revisarse según su categoría. El conjunto de referencia no incluye C#, alias, paquetes externos ni rutas calculadas.
