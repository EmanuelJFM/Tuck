# Auditoría de llamadas con MCP · Tuck 0.4

Se utilizó la misma muestra de 178 archivos de opencode-extension-vsc en 29755ed. Tuck indexó 177. El contenido de la extensión no se ejecutó ni modificó. Los resultados describen esta muestra y no predicen el desempeño en otros proyectos.

## Qué cambió en la auditoría

1. La importación dinámica de startEngine en tests/live.ts se perdía. Ahora aparece como llamada directa desde main.
2. Dos selecciones de implementación mediante `??` en el controlador se distinguen en impact como posibles. No se afirman como llamadas directas.
3. Doce consultas de funciones con nombre y línea coincidentes eran ambiguas. Las columnas permitieron identificar las 859 consultas sin error.
4. La resolución de parámetros, campos tipados, alias locales, reexportaciones e herencia recuperó enlaces como activate → OpenCodeController.restart.
5. Se corrigió también el comparador. Al instanciar una clase con constructor heredado se contrasta la clase instanciada. Esto incorporó 12 relaciones de AttachmentError a la referencia. No se descartaron discrepancias de la corrida final.

## Resultados

| Métrica | Resultado |
|---|---:|
| Consultas de funciones y métodos nombrados por MCP | 859 |
| Relaciones de referencia de TypeScript 5.9.3 | 1097 |
| Relaciones devueltas por Tuck | 1026 |
| Coincidencias | 1025 |
| Ausencias frente a la referencia | 72 |
| Adicionales | 1 |
| Cobertura frente a la referencia | 93,44 % |
| Coincidencia entre lo devuelto y la referencia | 99,90 % |

Se comparan destinos únicos por función de origen, por archivo, línea y nombre corto. El comparador consulta **calls**, no **impact**. No se cuentan las llamadas que el compilador no vincula a una declaración nombrada de la muestra. No se incluye C# en estas tasas. El control del grafo de archivos volvió a recuperar las 282 relaciones únicas de 338 referencias JS/TS/CSS.

En otra prueba, la migración de un índice 0.3 conservó una nota vinculada a protocol.ts. Se reconstruyeron 177 archivos una sola vez. Se verificó además la implementación Engine → HttpEngine y la de ISecretCipher en C#.

## Coste de seis consultas

Se comparó el texto de respuestas vía stdio con el tokenizador o200k_base. En 0.3 se pidió tuck_context con el nombre corto. En 0.4 se pidió tuck_graph en modo calls con la ruta y el símbolo ya conocidos. Son salidas distintas. Las primeras incluyen fragmentos y las segundas solo enlaces. El cálculo excluye descubrir la ruta, argumentos, envoltorio MCP, llamadas adicionales y razonamiento del agente.

| Consulta | Contexto 0.3 | Llamadas 0.4 |
|---|---:|---:|
| startEngine | 857 | 86 |
| connectManual | 802 | 131 |
| standalone | 200 | 84 |
| HttpEngine.json | 725 | 17 |
| v2Messages | 317 | 35 |
| activate | 202 | 89 |
| **Total** | **3103** | **442** |

Reducción del 85,8 % en texto devuelto. La lista de herramientas serializada por el SDK pasó de 569 a 623 tokens (+54). El efecto en la factura depende de cómo el cliente envíe los esquemas.

En Linux, con un índice nuevo por versión y 25 consultas de control sobre el mismo archivo, el máximo de memoria residente del proceso Tuck fue 21 696 KiB en 0.3 y 19 956 KiB en 0.4. La versión 0.4 también ejecutó las 859 consultas de símbolos. La mediana del control de archivo fue 1,64 y 1,70 ms respectivamente. Se midió el servidor, sin el cliente Python ni el compilador de referencia. Son observaciones de una corrida, no límites garantizados.

## Reproducción

Requiere un directorio de fuentes aislado, Node 22+, Python con mcp, tiktoken y psutil, y el binario 0.3 para la comparación opcional. El comparador usa la API de TypeScript con resolución Bundler. Las dependencias de auditoría no forman parte del ejecutable.

```bash
cargo build --release --locked
python tests/smoke.py target/release/tuck
python tests/client.py target/release/tuck
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts typescript@5.9.3
export NODE_PATH="$deps/node_modules"
root=/ruta/muestra
node tests/call-reference.cjs "$root" > "$deps/ref.json"
python tests/audit_mcp.py target/release/tuck "$root" "$deps/ref.json" > "$deps/run.json"
python tests/audit_mcp.py /ruta/tuck03 "$root" "$deps/ref.json" --baseline
cases=(src/host/engine/index.ts#startEngine src/host/engine/index.ts#connectManual src/host/engine/index.ts#standalone src/host/engine/http.ts#HttpEngine.json src/host/engine/wire.ts#v2Messages src/extension.ts#activate)
python tests/token_mcp.py /ruta/tuck03 "$root" "${cases[@]}" --baseline
python tests/token_mcp.py target/release/tuck "$root" "${cases[@]}"
```

## Discrepancias numeradas

Cada origen identifica la ruta y la declaración consultada. Para repetir un caso usa `tuck graph RUTA --mode calls --symbol 'NOMBRE@LÍNEA'`. La diferencia de writeZip se explica por la declaración .d.mts frente a la implementación .mjs. Las filas representan diferencias de destino, no necesariamente errores independientes.

| N.º | Tipo | Origen | Destino |
|---:|---|---|---|
| 1 | Ausente | `tests/context-search-host.test.ts` · `setup@44` | `src/host/sidebar/index.ts` · `Sidebar@177` |
| 2 | Ausente | `tests/context-search-host.test.ts` · `setup@44` | `src/host/workspace/index.ts` · `ContextIndex@85` |
| 3 | Ausente | `tests/live.ts` · `main@110` | `tests/live.ts` · `close@60` |
| 4 | Ausente | `tests/packaging.test.ts` · `writeZip@108` | `scripts/build-vs-common.d.mts` · `runPython@34` |
| 5 | Ausente | `tests/remote-pairing-host.test.ts` · `sendReq@397` | `src/core/controller/index.ts` · `receive@46` |
| 6 | Ausente | `tests/workspace-files.test.ts` · `sync@112` | `src/core/workspace/index.ts` · `syncReferences@410` |
| 7 | Ausente | `tests/workspace-files.test.ts` · `sync@112` | `src/host/workspace/coordination.ts` · `acquire@29` |
| 8 | Ausente | `tests/workspace-files.test.ts` · `preview@214` | `src/core/workspace/index.ts` · `preview@443` |
| 9 | Ausente | `tests/workspace-files.test.ts` · `pick@289` | `src/core/workspace/index.ts` · `pick@367` |
| 10 | Ausente | `tests/workspace-files.test.ts` · `id@411` | `src/core/workspace/index.ts` · `search@192` |
| 11 | Ausente | `src/sidecar/fs.ts` · `watchFiles@54` | `src/sidecar/fs.ts` · `onCreate@54` |
| 12 | Ausente | `src/sidecar/fs.ts` · `watchFiles@54` | `src/sidecar/fs.ts` · `onDelete@54` |
| 13 | Ausente | `src/sidecar/index.ts` · `stopGracefully@21` | `src/sidecar/server.ts` · `shutdown@18` |
| 14 | Ausente | `src/sidecar/platform.ts` · `selectFiles@199` | `src/sidecar/transport.ts` · `sendRequest@100` |
| 15 | Ausente | `src/sidecar/server.ts` · `attachCurrentView@57` | `src/sidecar/transport.ts` · `sendRequest@100` |
| 16 | Ausente | `src/sidecar/transport.ts` · `close@151` | `src/sidecar/transport.ts` · `reject@20` |
| 17 | Ausente | `src/sidecar/transport.ts` · `processLine@253` | `src/sidecar/transport.ts` · `resolve@19` |
| 18 | Ausente | `src/sidecar/transport.ts` · `processLine@253` | `src/sidecar/transport.ts` · `reject@20` |
| 19 | Ausente | `src/webview/Composer.tsx` · `Composer@126` | `src/webview/bridge.ts` · `getViewState@34` |
| 20 | Ausente | `src/webview/Composer.tsx` · `persistState@131` | `src/webview/bridge.ts` · `setViewState@35` |
| 21 | Ausente | `src/webview/Header.tsx` · `Header@28` | `src/webview/bridge.ts` · `getHostLabel@33` |
| 22 | Ausente | `src/webview/bridge.ts` · `request@48` | `src/webview/adapters/types.ts` · `isAvailable@7` |
| 23 | Ausente | `src/webview/bridge.ts` · `request@48` | `src/webview/adapters/types.ts` · `postMessage@8` |
| 24 | Ausente | `src/webview/bridge.ts` · `request@48` | `src/webview/bridge.ts` · `cancel@17` |
| 25 | Ausente | `src/webview/bridge.ts` · `subscribe@169` | `src/webview/adapters/types.ts` · `postMessage@8` |
| 26 | Ausente | `src/webview/bridge.ts` · `subscribe@169` | `src/webview/adapters/types.ts` · `subscribe@9` |
| 27 | Ausente | `src/webview/bridge.ts` · `subscribe@169` | `src/webview/bridge.ts` · `cancel@17` |
| 28 | Ausente | `src/webview/bridge.ts` · `subscribe@169` | `src/webview/bridge.ts` · `receive@17` |
| 29 | Ausente | `src/webview/bridge.ts` · `getViewState@210` | `src/webview/adapters/types.ts` · `getState@10` |
| 30 | Ausente | `src/webview/bridge.ts` · `setViewState@215` | `src/webview/adapters/types.ts` · `setState@11` |
| 31 | Ausente | `src/webview/main.tsx` · `App@32` | `src/webview/bridge.ts` · `command@20` |
| 32 | Ausente | `src/webview/main.tsx` · `App@32` | `src/webview/bridge.ts` · `subscribe@32` |
| 33 | Ausente | `src/webview/main.tsx` · `App@32` | `src/webview/bridge.ts` · `getHostLabel@33` |
| 34 | Ausente | `src/core/controller/index.ts` · `retireView@125` | `src/host/workspace/coordination.ts` · `whenIdle@7` |
| 35 | Ausente | `src/core/controller/index.ts` · `readManualProfile@253` | `src/core/contracts/platform.ts` · `get@73` |
| 36 | Ausente | `src/core/controller/index.ts` · `start@267` | `src/core/contracts/platform.ts` · `get@73` |
| 37 | Ausente | `src/core/controller/index.ts` · `start@267` | `src/core/contracts/platform.ts` · `get@79` |
| 38 | Ausente | `src/core/controller/index.ts` · `start@267` | `src/host/engine/index.ts` · `startEngine@147` |
| 39 | Ausente | `src/core/controller/index.ts` · `loadCatalog@484` | `src/core/contracts/platform.ts` · `get@73` |
| 40 | Ausente | `src/core/controller/index.ts` · `dispatch@617` | `src/core/contracts/platform.ts` · `set@74` |
| 41 | Ausente | `src/core/controller/index.ts` · `dispatch@617` | `src/host/workspace/coordination.ts` · `acquireWhenIdle@14` |
| 42 | Ausente | `src/core/controller/index.ts` · `dispatch@617` | `src/host/workspace/coordination.ts` · `acquire@29` |
| 43 | Ausente | `src/core/controller/index.ts` · `send@879` | `src/host/workspace/coordination.ts` · `acquire@29` |
| 44 | Ausente | `src/core/controller/index.ts` · `buildRemoteStatus@938` | `src/core/contracts/platform.ts` · `get@73` |
| 45 | Ausente | `src/core/controller/index.ts` · `buildRemoteStatus@938` | `src/host/engine/contract.ts` · `serverInfo@59` |
| 46 | Ausente | `src/core/controller/index.ts` · `buildRemoteStatus@938` | `src/host/engine/contract.ts` · `endpointMetadata@61` |
| 47 | Ausente | `src/core/controller/index.ts` · `buildV2Ticket@1026` | `src/core/contracts/platform.ts` · `set@74` |
| 48 | Ausente | `src/core/controller/index.ts` · `handleRemoteRequest@1091` | `src/core/contracts/platform.ts` · `get@73` |
| 49 | Ausente | `src/core/controller/index.ts` · `handleRemoteRequest@1091` | `src/core/contracts/platform.ts` · `set@74` |
| 50 | Ausente | `src/core/controller/index.ts` · `handleRemoteRequest@1091` | `src/core/contracts/platform.ts` · `get@79` |
| 51 | Ausente | `src/core/controller/index.ts` · `handleRemoteRequest@1091` | `src/core/contracts/platform.ts` · `set@80` |
| 52 | Ausente | `src/core/controller/index.ts` · `handleRemoteRequest@1091` | `src/core/contracts/platform.ts` · `delete@81` |
| 53 | Ausente | `src/core/controller/index.ts` · `handleRemoteRequest@1091` | `src/host/engine/contract.ts` · `close@78` |
| 54 | Ausente | `src/core/controller/index.ts` · `handleRemoteRequest@1091` | `src/host/engine/index.ts` · `startEngine@147` |
| 55 | Ausente | `src/core/workspace/index.ts` · `openReference@333` | `src/core/contracts/platform.ts` · `show@42` |
| 56 | Ausente | `src/core/workspace/index.ts` · `preview@443` | `src/host/workspace/coordination.ts` · `acquire@29` |
| 57 | Ausente | `src/core/workspace/index.ts` · `dispose@514` | `src/core/workspace/index.ts` · `dispose@80` |
| 58 | Ausente | `src/host/engine/index.ts` · `standalone@109` | `src/host/engine/process.ts` · `close@216` |
| 59 | Ausente | `src/host/sidebar/index.ts` · `selectFiles@163` | `src/host/workspace/index.ts` · `selectFiles@67` |
| 60 | Ausente | `src/host/sidebar/index.ts` · `resolveWebviewView@206` | `src/core/controller/index.ts` · `isCurrent@45` |
| 61 | Ausente | `src/host/sidebar/index.ts` · `resolveWebviewView@206` | `src/core/controller/index.ts` · `receive@46` |
| 62 | Ausente | `src/host/sidebar/index.ts` · `resolveWebviewView@206` | `src/core/controller/index.ts` · `dispose@47` |
| 63 | Ausente | `src/host/sidebar/index.ts` · `start@221` | `src/core/controller/index.ts` · `start@267` |
| 64 | Ausente | `src/host/workspace/index.ts` · `watchFiles@39` | `src/host/workspace/index.ts` · `onCreate@39` |
| 65 | Ausente | `src/host/workspace/index.ts` · `watchFiles@39` | `src/host/workspace/index.ts` · `onDelete@39` |
| 66 | Ausente | `src/webview/adapters/vscode.ts` · `resolveApi@13` | `src/webview/adapters/vscode.ts` · `acquireVsCodeApi@4` |
| 67 | Ausente | `src/webview/adapters/vscode.ts` · `postMessage@23` | `src/webview/adapters/vscode.ts` · `postMessage@12` |
| 68 | Ausente | `src/webview/adapters/vscode.ts` · `getState@35` | `src/webview/adapters/vscode.ts` · `getState@12` |
| 69 | Ausente | `src/webview/adapters/vscode.ts` · `setState@38` | `src/webview/adapters/vscode.ts` · `setState@12` |
| 70 | Ausente | `src/webview/adapters/webview2.ts` · `postMessage@51` | `src/webview/adapters/webview2.ts` · `postMessage@5` |
| 71 | Ausente | `src/webview/adapters/webview2.ts` · `subscribe@56` | `src/webview/adapters/webview2.ts` · `addEventListener@6` |
| 72 | Ausente | `src/webview/adapters/webview2.ts` · `subscribe@56` | `src/webview/adapters/webview2.ts` · `removeEventListener@7` |
| 73 | Adicional | `tests/packaging.test.ts` · `writeZip@108` | `scripts/build-vs-common.mjs` · `runPython@153` |
