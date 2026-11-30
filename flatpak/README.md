# Flatpak

Сборка без сети: все крейты перечислены в `cargo-sources.json`.

```sh
flatpak install --user flathub org.freedesktop.Platform//25.08 org.freedesktop.Sdk//25.08 \
    org.freedesktop.Sdk.Extension.rust-stable//25.08
cd flatpak
flatpak-builder --user --force-clean --repo=repo build-dir io.github.ugeenalex.UDrawThis.yml
flatpak build-bundle repo udrawthis.flatpak io.github.ugeenalex.UDrawThis
```

Установка бандла и запуск:

```sh
flatpak install --user udrawthis.flatpak
flatpak run io.github.ugeenalex.UDrawThis
```

После изменения `Cargo.lock` обновите список крейтов:

```sh
python3 gen-cargo-sources.py ../Cargo.lock cargo-sources.json
```
