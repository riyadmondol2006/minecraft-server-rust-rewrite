#!/usr/bin/env bash
# Run the real client on a PRIVATE Xvfb display only: never the user's Wayland/X desktop,
# never their GPU, audio device or session bus.
# Usage: tools/compat/run_client.sh :DISPLAY <launch_client.py args...>
set -euo pipefail
disp="$1"; shift
here="$(cd "$(dirname "$0")" && pwd)"
exec env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u XDG_SESSION_TYPE \
  DISPLAY="$disp" SDL_VIDEO_DRIVER=x11 SDL_VIDEODRIVER=x11 \
  LIBGL_ALWAYS_SOFTWARE=1 __GLX_VENDOR_LIBRARY_NAME=mesa GALLIUM_DRIVER=llvmpipe \
  VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json \
  VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json \
  ALSOFT_DRIVERS=null SDL_AUDIO_DRIVER=dummy \
  python3 -I "$here/launch_client.py" "$@"
