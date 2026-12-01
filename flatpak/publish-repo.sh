#!/bin/sh
# Готовит сайт GitHub Pages с flatpak-репозиторием приложения.
#   publish-repo.sh <ostree-репозиторий> <каталог сайта> <публичный URL сайта>
# Если задан FLATPAK_GPG_KEY (закрытый ключ в ASCII armor), коммиты и summary
# подписываются, а публичный ключ попадает в .flatpakref/.flatpakrepo.
set -eu

REPO=$1
SITE=$2
URL=${3%/}
APP=io.github.ugeenalex.UDrawThis
BRANCH=master

[ -d "$REPO/objects" ] || { echo "Нет ostree-репозитория в $REPO" >&2; exit 1; }

SIGN=""
GPG_LINE=""
if [ -n "${FLATPAK_GPG_KEY:-}" ]; then
    GNUPGHOME=$(mktemp -d)
    export GNUPGHOME
    printf '%s\n' "$FLATPAK_GPG_KEY" | gpg --batch --import
    KEYID=$(gpg --batch --list-secret-keys --with-colons | awk -F: '/^sec/ { print $5; exit }')
    SIGN="--gpg-sign=$KEYID --gpg-homedir=$GNUPGHOME"
    GPG_LINE="GPGKey=$(gpg --batch --export "$KEYID" | base64 -w0)"
    # shellcheck disable=SC2086
    flatpak build-sign $SIGN "$REPO" "$APP" "$BRANCH"
else
    echo "FLATPAK_GPG_KEY не задан: репозиторий публикуется без подписи" >&2
fi

# shellcheck disable=SC2086
flatpak build-update-repo $SIGN --generate-static-deltas --prune "$REPO"

mkdir -p "$SITE"
cp -a "$REPO" "$SITE/repo"

# Версия для проверки обновлений в окне «О программе».
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
printf '{ "version": "%s" }\n' "$VERSION" > "$SITE/version.json"

cat > "$SITE/udrawthis.flatpakrepo" <<REPOFILE
[Flatpak Repo]
Title=UDrawThis
Url=$URL/repo/
Homepage=https://github.com/ugeenalex/UDrawThis
Comment=Векторное рисование для UKeyAnimate
$GPG_LINE
REPOFILE

cat > "$SITE/udrawthis.flatpakref" <<REFFILE
[Flatpak Ref]
Name=$APP
Branch=$BRANCH
Title=UDrawThis
Url=$URL/repo/
RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo
IsRuntime=false
SuggestRemoteName=udrawthis
$GPG_LINE
REFFILE

if [ -n "$GPG_LINE" ]; then
    INSTALL="flatpak install --user $URL/udrawthis.flatpakref"
else
    INSTALL="flatpak remote-add --user --if-not-exists --no-gpg-verify udrawthis $URL/repo/
flatpak install --user udrawthis $APP"
fi

cat > "$SITE/index.html" <<HTML
<!doctype html>
<html lang="ru">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>UDrawThis</title>
<style>
  body { font: 16px/1.5 system-ui, sans-serif; max-width: 44rem; margin: 2rem auto; padding: 0 1rem; }
  pre { background: #f2f2f2; padding: .75rem 1rem; overflow-x: auto; border-radius: 6px; }
</style>
<h1>UDrawThis</h1>
<p>Векторное рисование для UKeyAnimate. Нужен Flatpak с подключённым Flathub.</p>
<h2>Установка</h2>
<pre>$INSTALL</pre>
<h2>Обновление</h2>
<pre>flatpak update</pre>
<h2>Запуск</h2>
<pre>flatpak run $APP</pre>
<p><a href="https://github.com/ugeenalex/UDrawThis">Исходный код</a> ·
<a href="https://github.com/ugeenalex/UDrawThis/releases">Релизы (бандлы .flatpak)</a></p>
</html>
HTML
echo "Сайт готов: $SITE"
