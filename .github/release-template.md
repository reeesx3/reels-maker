{{DRY_RUN}}## Reels Maker {{VERSION}}

{{CHANGES_RU}}

### Установка

1. Скачайте **`{{INSTALLER}}`** ({{SIZE_MIB}} МиБ) из списка файлов ниже.
2. Установщик не подписан сертификатом разработчика, поэтому Windows может показать окно
   «Система Windows защитила ваш компьютер». Нажмите **«Подробнее» → «Выполнить в любом случае»**.
3. Установка — для текущего пользователя, права администратора не нужны. Уже установленная
   программа обновится сама (или поставьте этот установщик поверх — настройки, ключи и модели
   сохранятся).

Проверить, что файл не подменён:

```powershell
(Get-FileHash .\{{INSTALLER}} -Algorithm SHA256).Hash
# должно быть: {{SHA256}}
```

Подтверждение, что файл собран GitHub Actions из этого репозитория (нужен [GitHub CLI](https://cli.github.com/)):

```powershell
gh attestation verify .\{{INSTALLER}} -R {{REPO}}
```

Все контрольные суммы — в `SHA256SUMS.txt`. Исходники сторонних компонентов (FFmpeg и его
библиотеки, сборочные скрипты) — в [deps-ffmpeg-…]({{DEPS_URL}}), ссылки — в окне «О программе».

---

## Reels Maker {{VERSION}} (English)

{{CHANGES_EN}}

### Install

1. Download **`{{INSTALLER}}`** ({{SIZE_MIB_EN}} MiB) from the assets below.
2. The installer is not code-signed, so Windows may show "Windows protected your PC".
   Click **More info → Run anyway**.
3. Installs for the current user, no admin rights needed. An installed copy updates itself (or
   run this installer over it — settings, keys and models are kept).

Verify the download: `(Get-FileHash .\{{INSTALLER}} -Algorithm SHA256).Hash` must be
`{{SHA256}}`; build provenance: `gh attestation verify .\{{INSTALLER}} -R {{REPO}}`.
