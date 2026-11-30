# Flatpak

Сборка без сети: все крейты перечислены в `cargo-sources.json`.

```sh
flatpak install --user flathub org.freedesktop.Platform//25.08 org.freedesktop.Sdk//25.08 \
    org.freedesktop.Sdk.Extension.rust-stable//25.08
cd flatpak
flatpak-builder --user --force-clean --repo=repo build-dir io.github.ugeenalex.UDrawThis.yml
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo repo udrawthis.flatpak io.github.ugeenalex.UDrawThis
```

Установка по ссылке, обновления и релизы — в [README проекта](../README.md#установка-и-обновление).
CI публикует репозиторий скриптом [`publish-repo.sh`](publish-repo.sh).

Установка локального бандла и запуск:

```sh
flatpak install --user udrawthis.flatpak
flatpak run io.github.ugeenalex.UDrawThis
```

После изменения `Cargo.lock` обновите список крейтов:

```sh
python3 gen-cargo-sources.py ../Cargo.lock cargo-sources.json
```
