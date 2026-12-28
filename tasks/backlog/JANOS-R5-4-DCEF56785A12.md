---
id: "JANOS-R5-4-DCEF56785A12"
kind: "debt"
title: "Ask whether a model sees pictures only when the first picture is sent, and keep waiting notes when that check is stopped (#3311)"
status: "open"
severity: "P2"
efecto: "codigo"
tipo_tarea: "delicado"
madurez: "lista"
depende_de: []
close_check: {"cmd": "set -o pipefail; (out=$(cargo +stable test --offline -p craft-anything-ai --lib a_waiting_note_is_kept_until_it_is_sent -- --nocapture 2>&1); rc=$?; printf \"%s\\n\" \"$out\"; [ \"$rc\" -eq 0 ] && printf \"%s\\n\" \"$out\" | grep -Eq \"test result: ok\\. [1-9][0-9]* passed\")", "expect": "exit_zero"}
owns: ["apps/craft-anything-cli/tests/live_rebuild.rs", "crates/ai/src/agent.rs", "crates/ai/src/http.rs", "crates/ai/src/lib.rs", "crates/ai/src/model.rs", "crates/ai/src/openai.rs", "crates/ai/src/rebuild/mod.rs", "crates/ai/src/rebuild/tests.rs", "crates/platform/src/cancel.rs", "tasks/backlog/JANOS-R5-4-DCEF56785A12.md"]
roadmap_group: "R5.4"
triage: "viable"
---

## Fuente

- [Issue upstream #3311](https://github.com/storytold/craft-anything/issues/3311) y `docs/ROADMAP.md`, R5.4 («Say per AI whether its model sees pictures»).
- Diagnóstico independiente del 2026-12-27: `~/scratch/craft-anything/expedientes/3311/diagnostico-astra.md`.
- Avance publicado en el fork, sin validar: rama `bugfix/r5.4-defer-auto-vision-probe`, `01198bad` (arreglo de notas en `667acdc5`).

## Triaje

Diferir la consulta de visión trasladó una espera al trabajo activo. Al cancelar allí se perdían las notas pendientes, porque el archivo se borraba antes. `667acdc5` las conserva; sus dos pruebas focales pasan. Faltan el resto de los controles y la revisión sobre el SHA final.

## Alcance

Terminar la rama existente. Quedan fuera los adjuntos recibidos durante una herramienta (ficha aparte), la desconexión general entre `sent()` y el canal, y la lectura anticipada de adjuntos con visión en No.

## Criterio de cierre

En las dos entradas de `crates/ai/src/rebuild/mod.rs`:

- los turnos de sólo texto hacen cero consultas de visión;
- la primera imagen válida produce una decisión que se reutiliza;
- al cancelar, el turno termina sin esperar la respuesta HTTP y sin admitir intentos nuevos;
- al reintentar, también desde la interfaz (`crates/ui-egui/src/project.rs`), texto e imagen se entregan una sola vez.

Un intento HTTP ya admitido puede completar su tráfico. La nota cuenta como entregada cuando `sent()` la retira al iniciar el envío. Tope: dos rondas de revisión.
