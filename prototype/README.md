# gigaam-proto — проверка GigaAM v4 на этом железе

Минимальный Rust-прототип: WAV → log-mel → GigaAM v4 CTC (int8, ONNX) → текст.
Проверялась только ASR-часть, без трея и вставки в поле.

## Откуда веса

- Конвертер: https://huggingface.co/istupakov/gigaam-v4-onnx (лицензия MIT)
  - `v4_ctc.int8.onnx` — 247 197 219 байт (~236 МиБ)
  - `v4_ctc_e2e_vocab.txt` — 146 токенов
- Базовая модель: https://huggingface.co/ai-sage/GigaAM-v4 (MIT)
- Тестовое аудио (официальное, из репозитория GigaAM):
  - https://cdn.chatwm.opensmodel.sberdevices.ru/GigaAM/example.wav
  - https://cdn.chatwm.opensmodel.sberdevices.ru/GigaAM/long_example.wav

SHA-256:

```
0baf443323183ebd8570fdf22c2221820dd37a2d4f2e22cd44ba53c35ea7479a  v4_ctc.int8.onnx
c6a37fab667d53c37e66835c90083808daa116c3993c5e93ce518b5a3896de6e  v4_ctc_e2e_vocab.txt
d8aaaa18a5098d7c6de0595ae7ac1e64cacd0d4022af3595213bdaf23be77e69  example.wav
1868ece0195dfa9fc2394be24865d1133c8452a8292a397db45ba8c3ed9e01e3  long_example.wav
```

## Почему load-dynamic

`ort 2.0.0-rc.15` по умолчанию тянет prebuilt ONNX Runtime 1.31, собранный
против glibc ≥ 2.38 (`__isoc23_strtol`). На Ubuntu 22.04 (glibc 2.35) линковка
падает. Обход: `load-dynamic` + `onnxruntime` из pip (1.23.2, manylinux,
базовая glibc 2.27):

```bash
python3 -m pip install --user onnxruntime
export ORT_DYLIB_PATH="$HOME/.local/lib/python3.10/site-packages/onnxruntime/capi/libonnxruntime.so.1.23.2"
```

## Сборка и запуск

```bash
cargo build --release
./target/release/gigaam-proto <model.onnx> <vocab.txt> <audio.wav>
```

## Результаты на i5-4590 (4 ядра, без GPU)

| Аудио | Длительность | Инференс | RTF | Пик RSS |
| --- | --- | --- | --- | --- |
| example.wav | 11.29 с | 0.87 с | 0.077 | ~470 МБ |
| long_example.wav | 71.25 с | 8.55 с | 0.120 | ~1.3 ГБ |

- Загрузка модели: 1.0–1.6 с (держать резидентной).
- Короткие фразы: память ~0.5 ГБ. Длинные записи: тензоры растут линейно,
  поэтому для диктовки резать на чанки 20–30 с.
- Тишина/шум без VAD → галлюцинации в 1 символ (`Д.`, `M.`). Нужен VAD-гейт.
- В этой VM нет реального микрофона (только `auto_null.monitor`), живой
  микрофонный тракт здесь не проверить.
