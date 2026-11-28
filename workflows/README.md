# Workflow templates

ComfyUI API-format graphs with `{{placeholders}}`. The `_artlab` block names the
template, its model, the defaults, and (for multi-reference templates) the
reference slots. The server fills them by walking the JSON (see
`artlab-core::workflow`); user text is inserted as a JSON string value, never
spliced into raw JSON.

- `sdxl-text2img.json`: Juggernaut XL v9, 1024x1024, 25 steps dpmpp_2m karras cfg 5.
- `klein-multiref.json`: FLUX.2 klein 4B fp8 (distilled: 4 steps, cfg 1, euler), 1 to 4
  reference pictures through a `ReferenceLatent` chain, 1024x1024 out. Flattened from
  the official template `image_flux2_klein_image_edit_4b_distilled.json`.

- `klein-text2img.json` (M2): the klein graph without the reference slots; the Make page's second model.
- `zimage-text2img.json` (M2): Z-Image Turbo bf16 (UNETLoader + ModelSamplingAuraFlow shift 3,
  KSampler 8 steps res_multistep/simple cfg 1, EmptySD3LatentImage, CLIPLoader type lumina2 with
  qwen_3_4b, VAE ae.safetensors), flattened from ComfyUI's own blueprint "Text to Image (Z-Image-Turbo)".
  Heavy: 12 GB diffusion model; marked "heavy" on the Make page.
- `upscale-4x.json` (M2): LoadImage -> UpscaleModelLoader (`{{upscale_model}}`: 4x-UltraSharp or
  RealESRGAN_x4plus) -> ImageUpscaleWithModel -> SaveImage; one reference slot = the input picture.

All five were checked node by node (class names, input names, combo choices) against
`GET /object_info` of the live ComfyUI (1023 classes).
