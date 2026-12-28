---
id: "JANOS-R2-9-7BA96A9A5DA9"
kind: "debt"
title: "Two window limiters run together after the merge: keep only window_limit as the emitter of GPU texture limits (#3326)"
status: "open"
severity: "P2"
efecto: "codigo"
tipo_tarea: "delicado"
madurez: "lista"
depende_de: []
close_check: {"cmd": "set -o pipefail; ! git grep -n 'fn clamp_window_to_texture_limit' -- crates/ui-egui/src && (out=$(cargo +stable test --offline -p craft-anything window_pixels_respect_texture_limit -- --nocapture 2>&1); rc=$?; printf \"%s\\n\" \"$out\"; [ \"$rc\" -eq 0 ] && printf \"%s\\n\" \"$out\" | grep -Eq \"test result: ok\\. [1-9][0-9]* passed\")", "expect": "exit_zero"}
owns: ["apps/craft-anything/src/main.rs", "crates/ui-egui/src/lib.rs", "crates/ui-egui/src/window_limit.rs", "crates/ui-egui/tests/headless_parity.rs", "crates/ui-egui/tests/smoke.rs", "tasks/backlog/JANOS-R2-9-7BA96A9A5DA9.md"]
roadmap_group: "R2.9"
triage: "viable"
---

## Fuente

- [Issue upstream #3326](https://github.com/storytold/craft-anything/issues/3326) y PR upstream #3358 (rama `bugfix/r2.9-clamp-window-gpu-texture`, `df741b6c`).
- Diagnóstico independiente del 2026-12-27: `~/scratch/craft-anything/expedientes/3326/diagnostico-astra.md`. Cuatro dictámenes previos en `~/scratch/craft-anything/expedientes/auditorias/craft-3326-r{1..4}/dictamen.md`.

## Triaje

La rama consolidada contiene dos limitadores del mismo defecto:

- `a669045a` (ficha cerrada `JANOS-R2-9-BD85E1C9627F`): `clamp_window_to_texture_limit` en `crates/ui-egui/src/lib.rs`, llamado al arrancar y en cada cuadro.
- `32493a95` (#3326): `window_limit::keep_within_gpu` en `crates/ui-egui/src/window_limit.rs`.

`lib.rs` llama a ambos en el mismo cuadro. Según el diagnóstico, por lectura del código, el primero todavía encola máximos antes del zoom final y repite `InnerSize` si el sistema rechaza el ajuste; la ventana puede encogerse o repintarse sin parar. Falta reproducirlo con una prueba.

`32493a95` se conserva: evita que un máximo intermedio recorte la ventana en macOS. El rechazo de la ronda 4 (682 → 684 puntos) corresponde a restaurar el mínimo de la ventana, sin exceder la GPU.

## Alcance

1. Dejar `window_limit` como único emisor y retirar la vía de `a669045a` en `main.rs` y `lib.rs`.
2. Adaptar `window_pixels_respect_texture_limit` a la vía única con la misma cobertura.
3. Actualizar las filas `set_max_texture_dimension` y `clamp_window_to_texture_limit` de `crates/ui-egui/tests/headless_parity.rs`.

Fuera de alcance: tamaño anterior cuando coinciden zoom y arrastre, y la comprobación en escritorio real que `docs/ROADMAP.md` mantiene abierta.

## Criterio de cierre

Con un límite L informado y las ventanas principal y de actividad en L−1, L y L+1, con escala fraccionaria y zoom que sube y baja entre pasadas:

- mínimo ≤ máximo ≤ L tras el redondeo del sistema, y todo exceso queda corregido;
- una dimensión entre el mínimo y el máximo se conserva;
- sin cambios de tamaño o zoom, cesan las órdenes, también cuando el sistema rechaza el ajuste.

El `close_check` comprueba la vía única y la prueba de escritorio. El revisor comprueba el resto de la matriz en `crates/ui-egui/tests/smoke.rs`.

Restaurar el mínimo de la ventana es comportamiento correcto y no motiva un rechazo. Tope: dos rondas de revisión.
