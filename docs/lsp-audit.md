# Auditoría MCP con LSP automático · Tuck 0.5.0

Muestra de opencode-extension-vsc en `29755ed646fff3ec2af8e8c09086dac078dadbc1`. De 178 archivos, Tuck indexó 177. Se trabajó con una copia sin instalar dependencias ni ejecutar código de la extensión. Comparación de llamadas directas de 859 funciones y métodos nombrados con las firmas resueltas por TypeScript 5.9.3. Se agrupan destinos por archivo, línea y nombre simple. El resultado mide coincidencias con esa referencia estática, que también puede diferir del comportamiento en ejecución.

| Medición Linux | LSP apagado | tsgo | Servidor Node |
|---|---:|---:|---:|
| Coincidencias de 1097 | 1025 | 1069 | 1069 |
| Cobertura de la referencia | 93,44 % | 97,45 % | 97,45 % |
| Enlaces faltantes | 72 | 28 | 28 |
| Enlaces adicionales | 1 | 1 | 1 |
| Errores de consulta MCP | 0 | 0 | 0 |
| Primera consulta callers tras indexar | 2,4 ms | 2826,8 ms | 4880,0 ms |
| Pico RSS combinado observado durante las consultas | 19,5 MiB | 233,6 MiB | 411,9 MiB |
| RSS final de Tuck | 19,5 MiB | 20,0 MiB | 20,1 MiB |
| Tokens en la lista de herramientas MCP | 623 | 623 | 623 |

Se recuperaron 44 relaciones sin perder ninguna coincidencia anterior. Por ejemplo, `sync` en tests/workspace-files.test.ts, línea 112, recuperó los destinos `syncReferences` y `acquire`. Los dos servidores dieron las mismas discrepancias. En el índice completo se guardaron 137 enlaces entre 880 candidatos. Ese recuento incluye otros contenedores y sitios de llamada que quedan fuera de las 859 consultas comparadas.

Una corrida por configuración, con directorios de datos nuevos. Se sumó el RSS de Tuck y sus descendientes cada 25 ms a partir de la primera consulta de símbolo. El muestreo puede omitir picos cortos y contar memoria compartida varias veces. Los límites internos del servidor son orientativos. Los 623 tokens corresponden a la serialización de las siete herramientas con el SDK Python y o200k_base. Queda por medir el gasto total de una tarea de agente.

## Reproducción

Usa una copia limpia de la extensión en la revisión indicada y las versiones de servidor del [README](../README.md). El siguiente ejemplo es para Bash con Node, npm y Python en un entorno de pruebas. Elige un directorio externo a la extensión para instalar las dependencias de prueba.

```sh
cargo build --release --locked
python -m pip install 'mcp>=1.12,<2' psutil tiktoken
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts typescript@5.9.3 typescript-language-server@4.3.4 @typescript/native-preview@7.0.0-dev.20260707.2
project=/ruta/a/opencode-extension-vsc
NODE_PATH="$deps/node_modules" node tests/call-reference.cjs "$project" > "$deps/reference.json"
audit() { python tests/audit_mcp.py target/release/tuck "$project" "$deps/reference.json"; }
TUCK_LSP=off audit
PATH="$deps/node_modules/.bin:$PATH" audit
TUCK_TS_LSP="$deps/node_modules/typescript-language-server/lib/cli.mjs" audit
```

La prueba `tests/lsp.py` comprueba rutas con espacios y Unicode, posiciones UTF-16, consulta inválida, activación diferida, enlaces inversos, exclusión voluntaria y caducidad. En pruebas adicionales dos clientes simultáneos de la CLI usando la misma base iniciaron un único proceso tsgo. La migración desde 0.4 conservó una nota anclada y la segunda sincronización reindexó cero archivos.

## Discrepancias pendientes con ambos servidores

Cada fila indica la definición consultada y el destino que difiere. Los números 4 y 29 representan dos caras de la misma discrepancia entre declaración e implementación de runPython. Las posibles relaciones de impact quedan fuera de esta prueba de llamadas directas.

| Nº | Diferencia | Origen | Destino |
|---:|---|---|---|
| 1 | Falta | `tests/context-search-host.test.ts:44 setup` | `src/host/sidebar/index.ts:177 Sidebar` |
| 2 | Falta | `tests/context-search-host.test.ts:44 setup` | `src/host/workspace/index.ts:85 ContextIndex` |
| 3 | Falta | `tests/live.ts:110 main` | `tests/live.ts:60 close` |
| 4 | Falta | `tests/packaging.test.ts:108 writeZip` | `scripts/build-vs-common.d.mts:34 runPython` |
| 5 | Falta | `src/sidecar/platform.ts:199 selectFiles` | `src/sidecar/transport.ts:100 sendRequest` |
| 6 | Falta | `src/sidecar/server.ts:57 attachCurrentView` | `src/sidecar/transport.ts:100 sendRequest` |
| 7 | Falta | `src/webview/Composer.tsx:126 Composer` | `src/webview/bridge.ts:34 getViewState` |
| 8 | Falta | `src/webview/Composer.tsx:131 persistState` | `src/webview/bridge.ts:35 setViewState` |
| 9 | Falta | `src/webview/Header.tsx:28 Header` | `src/webview/bridge.ts:33 getHostLabel` |
| 10 | Falta | `src/webview/bridge.ts:48 request` | `src/webview/bridge.ts:17 cancel` |
| 11 | Falta | `src/webview/bridge.ts:169 subscribe` | `src/webview/bridge.ts:17 receive` |
| 12 | Falta | `src/webview/bridge.ts:210 getViewState` | `src/webview/adapters/types.ts:10 getState` |
| 13 | Falta | `src/webview/bridge.ts:215 setViewState` | `src/webview/adapters/types.ts:11 setState` |
| 14 | Falta | `src/webview/main.tsx:32 App` | `src/webview/bridge.ts:20 command` |
| 15 | Falta | `src/webview/main.tsx:32 App` | `src/webview/bridge.ts:32 subscribe` |
| 16 | Falta | `src/webview/main.tsx:32 App` | `src/webview/bridge.ts:33 getHostLabel` |
| 17 | Falta | `src/core/controller/index.ts:253 readManualProfile` | `src/core/contracts/platform.ts:73 get` |
| 18 | Falta | `src/core/controller/index.ts:267 start` | `src/host/engine/index.ts:147 startEngine` |
| 19 | Falta | `src/core/controller/index.ts:484 loadCatalog` | `src/core/contracts/platform.ts:73 get` |
| 20 | Falta | `src/core/controller/index.ts:938 buildRemoteStatus` | `src/core/contracts/platform.ts:73 get` |
| 21 | Falta | `src/core/controller/index.ts:1091 handleRemoteRequest` | `src/core/contracts/platform.ts:73 get` |
| 22 | Falta | `src/core/controller/index.ts:1091 handleRemoteRequest` | `src/core/contracts/platform.ts:80 set` |
| 23 | Falta | `src/core/controller/index.ts:1091 handleRemoteRequest` | `src/host/engine/index.ts:147 startEngine` |
| 24 | Falta | `src/host/engine/index.ts:109 standalone` | `src/host/engine/process.ts:216 close` |
| 25 | Falta | `src/host/sidebar/index.ts:163 selectFiles` | `src/host/workspace/index.ts:67 selectFiles` |
| 26 | Falta | `src/webview/adapters/vscode.ts:13 resolveApi` | `src/webview/adapters/vscode.ts:4 acquireVsCodeApi` |
| 27 | Falta | `src/webview/adapters/vscode.ts:35 getState` | `src/webview/adapters/vscode.ts:12 getState` |
| 28 | Falta | `src/webview/adapters/vscode.ts:38 setState` | `src/webview/adapters/vscode.ts:12 setState` |
| 29 | Adicional | `tests/packaging.test.ts:108 writeZip` | `scripts/build-vs-common.mjs:153 runPython` |
