Reuse one NVIDIA driver session for GPU monitoring.

**Fixed**

- The performance panel reads NVIDIA GPU utilization, VRAM and power through NVML. This avoids repeated nvidia-smi launches that could cause memory growth and freezes on some devices.

Update a device from Settings → Check/Update.
