#!/bin/sh
# Fetches the models Atlas runs locally into ./.models: docling's PDF models
# (layout, OCR, TableFormer) and multilingual-e5-small, which cuts passages
# and embeds them. Every file is checked against the digests pinned below, because
# docling's models-v1 release is rolling. The Docker build runs this script;
# run it once from the repository root before running the tests.
set -eu

DOCLING=https://github.com/docling-project/docling.rs/releases/download/models-v1
E5=https://huggingface.co/intfloat/multilingual-e5-small/resolve/614241f622f53c4eeff9890bdc4f31cfecc418b3

digest() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

fetch() { # url path sha256
  if [ -f "$2" ] && [ "$(digest "$2")" = "$3" ]; then return; fi
  mkdir -p "$(dirname "$2")"
  curl -fsSL --retry 8 --connect-timeout 30 -o "$2.part" "$1"
  [ "$(digest "$2.part")" = "$3" ] || { echo "checksum mismatch: $1" >&2; rm -f "$2.part"; exit 1; }
  mv "$2.part" "$2"
  echo "fetched $2"
}

fetch $DOCLING/layout_heron_int8.onnx .models/layout_heron_int8.onnx 387be1f67bd58ec7fc575c53966492890d91af0810866bb383af45a18cc66161
fetch $DOCLING/ocr_det.onnx .models/ocr_det.onnx 090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f
fetch $DOCLING/ocr_rec_v6.onnx .models/ocr_rec_v6.onnx 6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884
fetch $DOCLING/ocr_rec_v6_dict.txt .models/ocr_rec_v6_dict.txt b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d
fetch $DOCLING/ocr_textline_ori.onnx .models/ocr_textline_ori.onnx 54379ae5174d026780215fc748a7f31910dee36818e63d49e17dc598ecc82df7
fetch $DOCLING/encoder.onnx .models/tableformer/encoder.onnx 6042884931d4a5b0c651676e53d7b40d6658fbc3d0c197ed5bf37386ff8aa96b
fetch $DOCLING/decoder.onnx .models/tableformer/decoder.onnx 6d375047368e0374dff7cb60bfda4df2cc459f05ec091b6223ec082b8155fd53
fetch $DOCLING/decoder.onnx.data .models/tableformer/decoder.onnx.data e72d3dff7a2cf4b6f490facb8518dc134ab715e483e8cdbd7e914fd5f19c20bd
fetch $DOCLING/bbox.onnx .models/tableformer/bbox.onnx a3cd88ae198bd8ae3338fbb89cf2f054474c964ae5001611727db7240eaf1125
fetch $DOCLING/bbox.onnx.data .models/tableformer/bbox.onnx.data e936773730de30a2d10528f69e064fd9fd222259aa65078c421f3186b5b7e36a
fetch $DOCLING/MODELS_NOTICE.md .models/MODELS_NOTICE.md 2b334a854da0ebe7eb0a64be71233a61b73ee39e3cd77a71b71f2809913fc526
fetch $DOCLING/LICENSE-Apache-2.0.txt .models/LICENSE-Apache-2.0.txt 074e6e32c86a4c0ef8b3ed25b721ca23aca83df277cd88106ef7177c354615ff
fetch $DOCLING/LICENSE-CDLA-Permissive-2.0.txt .models/LICENSE-CDLA-Permissive-2.0.txt 4531a67d443284d93ffed0803df5b10634aff21c3d77e381f2d48af01d875868
fetch $DOCLING/LICENSE-MIT.txt .models/LICENSE-MIT.txt b05785f9f18e6716bab63424b11454513b9943a222595b70411009202fc592b5
fetch $E5/tokenizer.json .models/e5/tokenizer.json 0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39
fetch $E5/onnx/model.onnx .models/e5/model.onnx ca456c06b3a9505ddfd9131408916dd79290368331e7d76bb621f1cba6bc8665
fetch $E5/config.json .models/e5/config.json 69137736cab8b8903a07fe8afaafdda25aac55415a12a55d1bffa9f581abf959
fetch $E5/special_tokens_map.json .models/e5/special_tokens_map.json d05497f1da52c5e09554c0cd874037a083e1dc1b9cfd48034d1c717f1afc07a7
fetch $E5/tokenizer_config.json .models/e5/tokenizer_config.json a1d6bc8734a6f635dc158508bef000f8e2e5a759c7d92f984b2c86e5ff53425b
