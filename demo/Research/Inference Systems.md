# Inference Systems

# Open-source LLM inference systems: state of the art

## Summary

Four engines dominate serving on datacenter GPUs: **vLLM**, **SGLang**, **NVIDIA TensorRT-LLM**, and **LMDeploy**. **llama.cpp** (with Ollama on top) dominates local, CPU, and consumer hardware. Most of the recent progress is in the layer around the engine: disaggregated prefill and decode, KV-cache offloading and routing, and Kubernetes-native orchestration. Those techniques are now common across engines.

## Core techniques

- **Paged KV cache and continuous batching.** PagedAttention (vLLM) and similar block allocators are now baseline. They avoid memory fragmentation and let requests join and leave a batch at every step.
- **Prefix and radix caching.** SGLang's RadixAttention and vLLM's automatic prefix caching reuse KV state for shared system prompts, multi-turn chats, and RAG contexts.
- **Chunked prefill and scheduling.** Long prompts are split so they do not stall decoding for other users.
- **Prefill/decode disaggregation.** Prefill (compute-bound) and decode (memory-bandwidth-bound) run on separate worker pools, with KV blocks transferred between them. Used by Dynamo, llm-d, SGLang, and Mooncake.
- **KV-cache tiering.** Cache is offloaded from GPU to CPU, local SSD, or remote memory. LMCache and Mooncake are the main open examples.
- **Speculative decoding.** EAGLE/EAGLE-3, Medusa, and built-in multi-token-prediction heads for draft-and-verify decoding.
- **Quantization.** FP8 is mainstream on Hopper and newer. FP4 (NVFP4 and similar) is arriving on Blackwell. AWQ and GPTQ cover 4-bit weights, and GGUF k-quants cover CPU and edge.
- **MoE serving.** Expert parallelism and fast all-to-all communication (DeepEP, and the wide-EP patterns in SGLang and vLLM) matter for large sparse models.
- **Kernels.** FlashAttention, FlashInfer, FlashMLA (for DeepSeek-style latent attention), DeepGEMM, Triton, and CUTLASS.

## Engines

| System | Strengths | Typical use | Notes |
|---|---|---|---|
| **vLLM** (Apache-2.0) | Broadest model and hardware support (NVIDIA, AMD, TPU, Intel, CPU); PagedAttention, prefix caching, spec decoding, multi-LoRA; OpenAI-compatible server; V1 engine with a low-overhead scheduler | Default general-purpose serving | Large contributor base; the usual reference point |
| **SGLang** (Apache-2.0) | Fast structured/constrained generation; RadixAttention; prefill/decode disaggregation; large-scale MoE deployments | High-throughput serving, agent and JSON workloads, large MoE models | Strong on DeepSeek-class models |
| **TensorRT-LLM** (Apache-2.0) | Usually the highest raw throughput on NVIDIA GPUs; FP8/FP4, in-flight batching, Triton integration | Max performance on NVIDIA fleets | More involved builds; tied to NVIDIA hardware |
| **LMDeploy** (Apache-2.0, OpenMMLab) | TurboMind engine; strong 4-bit weight-quantized serving | Efficient serving of InternLM/Qwen-family models | Smaller ecosystem than vLLM/SGLang |
| **llama.cpp** (MIT) | GGUF quantization; runs on CPU, Metal, CUDA, Vulkan, and more; minimal dependencies | Laptops, edge, self-hosting | Its server is the base for many tools |
| **Ollama** (MIT) | Easy model management on top of llama.cpp | Individual developers, local dev | Convenience layer, not a high-throughput server |
| **MLC-LLM / TVM** (Apache-2.0) | Compiler-based; runs on phones, browsers (WebGPU), and diverse accelerators | On-device and cross-platform | Compiler toolchain adds complexity |
| **ExLlamaV2/V3** (MIT) | EXL2/EXL3 quantization for fast single-GPU inference on consumer cards | Enthusiast local inference | Narrower scope |
| **Hugging Face TGI** | Mature Rust server with Hugging Face model integration | Existing HF-centric stacks | Development has slowed and HF has pointed users toward vLLM/SGLang; check current status before adopting |

## Orchestration and distributed serving

- **NVIDIA Dynamo** (Apache-2.0): a datacenter orchestration layer that wraps vLLM, SGLang, or TensorRT-LLM. It provides disaggregated serving, KV-aware routing, and KV offload through its KV block manager.
- **llm-d** (Kubernetes-native, backed by Red Hat, Google, IBM, and others): cache-aware request routing and disaggregated serving on top of vLLM, using the Kubernetes Gateway API inference extension.
- **KV-cache layers**: LMCache (shared and tiered cache across engines) and Mooncake (a KV-cache-centric disaggregated architecture from Moonshot AI).
- **General serving**: Ray Serve and KServe host vLLM and similar engines. The Kubernetes ecosystem is converging on the Gateway API inference extension for routing.

## Practical guidance

- **Maximum throughput on NVIDIA datacenter GPUs:** TensorRT-LLM or SGLang, possibly under Dynamo, with FP8 or FP4.
- **General production API with broad model coverage:** vLLM. It is the safe default.
- **Heavy prefix reuse, agents, or structured output:** SGLang or vLLM with prefix caching.
- **Very large MoE models:** SGLang or vLLM with expert parallelism and disaggregation, using DeepEP-style communication.
- **Laptop, edge, or CPU:** llama.cpp, directly or through Ollama.
- **AMD, TPU, or Intel accelerators:** vLLM, which has the widest backend support.

## Open questions and trends

- Consolidation around a few engines, with differentiation moving to the scheduler, caching, and routing layers.
- Long-context and reasoning workloads, with long decodes and large KV caches, are pushing KV tiering and offload into standard features.
- FP4 inference on Blackwell and the accuracy trade-offs it brings.
- Standardized Kubernetes routing and autoscaling for LLM traffic.
- Benchmark results depend heavily on hardware, model, and workload mix. Compare engines on your own traffic before committing.

*Source: written from the assistant's general knowledge, not verified against current sources. Check versions, licenses, and project status before relying on them.*
