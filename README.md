# UDrawThis

Векторный редактор только для рисования — компаньон [UKeyAnimate](https://github.com/ugeenalex).
Персонаж рисуется по слоям, а слои экспортируются в риг UKeyAnimate (`.ukey` + PNG).

Статус: этап 1 (каркас). Работают холст с паном и зумом, карандаш со сглаживанием,
прямоугольник, эллипс, треугольник, слои, отмена и повтор.

## Сборка

```sh
cargo run --release -p ud_app
cargo test --workspace
```

На Linux нужен драйвер Vulkan (Mesa) — холст рисуется через vello на GPU.

## Flatpak

```sh
flatpak install flathub org.freedesktop.Platform//25.08 org.freedesktop.Sdk//25.08 \
  org.freedesktop.Sdk.Extension.rust-stable//25.08
flatpak-builder --user --install --force-clean build-dir flatpak/io.github.ugeenalex.UDrawThis.yml
flatpak run io.github.ugeenalex.UDrawThis
```

CI собирает бандл `udrawthis.flatpak` на каждый PR (артефакт в Actions):
`flatpak install --user udrawthis.flatpak`.

## Управление

| Действие | Ввод |
| --- | --- |
| Пан | средняя кнопка, пробел + перетаскивание, колесо |
| Зум | Ctrl + колесо, Ctrl+0 — вписать, Ctrl+1 — 100 % |
| Инструменты | B карандаш, M прямоугольник, L эллипс, Y треугольник |
| Shift / Alt | ровные стороны / от центра |
| Отмена | Ctrl+Z, повтор Ctrl+Shift+Z |

## Крейты

| Крейт | Назначение |
| --- | --- |
| `ukey_format` | serde-типы формата `.ukey` v1 и проверка его правил |
| `ud_model` | документ, узлы, стили, команды и история |
| `ud_scene` | документ → плоский список команд отрисовки |
| `ud_render_vello` | рендер холста на GPU через vello |
| `ud_tools` | инструменты как конечные автоматы |
| `ud_app` | приложение на egui + egui_dock |
