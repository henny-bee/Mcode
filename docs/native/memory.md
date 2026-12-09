# Memory on Windows

How to measure MCode's memory on Windows, where it goes, and the results
recorded on December 9, 2026.

## What Task Manager shows

| Column | What it counts |
| --- | --- |
| Processes → Memory | Private pages in RAM right now (private working set) |
| Details → Commit size | Every private page the process has reserved, in RAM or paged out |
| Details → Shared GPU memory | GPU resources placed in system RAM |
| Details → Dedicated GPU memory | GPU resources in the GPU's own memory |

Read them with two things in mind:

- When the app goes quiet, MCode empties its working set
  (`crates/monocode-gpui/src/app/diagnostics/gpu_trim.rs`). Memory then drops
  to about 20 MB, but that shows pages moved out of RAM, not memory freed.
  Compare commit size and GPU memory instead.
- On integrated graphics (AMD Radeon, Intel), dedicated GPU memory is a fixed
  slice of RAM the firmware reserves, and shared GPU memory comes from normal
  RAM. The driver also maps some GPU resources into the process as
  write-combined pages. Those pages count in Memory and in Shared GPU memory
  at once, so don't add the two columns together.

## Where it goes

At a 2560×1392 window:

| Part | Size | Notes |
| --- | --- | --- |
| Swap chain | 14 MB per buffer, 2 buffers | Window-sized, in dedicated GPU memory |
| Path textures | Size of the area the paths cover | 4× MSAA target plus its resolve copy. Window-sized, they were about 71 MB of driver-mapped memory |
| Instance buffers | The driver keeps several times their size | Grow with the busiest frame, shrink after 10 s at under a quarter full |
| Sprite atlases | Grow with glyphs, icons and images drawn | Emptied by the idle trim, then refilled with what is on screen |
| Process heap | App data | Compacted by the idle trim |

The renderer code is in `vendor/gpui-pre-windows/src/directx_renderer.rs`.

## Measure

Pick the process that owns the window. The `visual-mcp` helper runs the same
executable without one.

```powershell
$p = Get-Process monocode-gpui | Where-Object MainWindowHandle -ne 0
$c = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($p.Id)"
"Memory {0:N0} MB, commit {1:N0} MB" -f ($c.WorkingSetPrivate / 1MB), ($c.PrivateBytes / 1MB)
(Get-Counter "\GPU Process Memory(pid_$($p.Id)_*)\*").CounterSamples |
    Where-Object CookedValue -gt 0 |
    ForEach-Object { "{0}: {1:N0} MB" -f ($_.Path -split '\\')[-1], ($_.CookedValue / 1MB) }
```

To see how much of the commit is driver-mapped GPU memory, sum the committed
private regions marked `PAGE_WRITECOMBINE`:

```powershell
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Regions {
  [StructLayout(LayoutKind.Sequential)] struct MBI { public IntPtr Base, AllocBase; public uint AllocProtect; public ushort Partition; public IntPtr Size; public uint State, Protect, Type; }
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
  [DllImport("kernel32.dll")] static extern IntPtr VirtualQueryEx(IntPtr h, IntPtr a, out MBI m, IntPtr l);
  public static double WriteCombinedMB(int pid) {
    var h = OpenProcess(0x0410, false, pid); long addr = 0, total = 0; MBI m;
    while (VirtualQueryEx(h, (IntPtr)addr, out m, (IntPtr)Marshal.SizeOf(typeof(MBI))) != IntPtr.Zero) {
      if (m.State == 0x1000 && m.Type == 0x20000 && (m.Protect & 0x400) != 0) total += (long)m.Size;
      addr = (long)m.Base + (long)m.Size; if (addr <= 0) break;
    }
    return total / 1048576.0;
  }
}
"@
"Driver-mapped {0:N0} MB" -f [Regions]::WriteCombinedMB($p.Id)
```

To compare two builds, run each as an isolated copy with the same window size
and the same fixtures, so neither touches your data:

```powershell
$env:MONOCODE_NATIVE_DATA_DIR = "$env:TEMP\mcode-memory-test"
.\monocode-gpui.exe --dev-data --chat-fixture --visual-fixture
```

Wait at least 15 seconds before measuring.

## Recorded results

December 9, 2026, on Windows 11 with AMD Radeon integrated graphics. Each run
was an isolated copy at a 2560×1392 window showing the chart fixture, measured
15 and 100 seconds after start. "Before" is a release build of `c39eb5e`;
"after" is a `native-dev` build with path textures sized to the paths, 2 swap
chain buffers, shrinking instance buffers and heap compaction. GPU memory
doesn't depend on the build profile.

| Measure | Before | After |
| --- | --- | --- |
| GPU memory committed | 163–170 MB | 56–64 MB |
| Shared GPU memory | 107–121 MB | 38 MB |
| Driver-mapped memory in the process | 121–128 MB | 28–36 MB |
| Commit size | 174–181 MB | 62–71 MB |

Screenshots of both builds matched pixel for pixel, apart from a git counter
and a 1 px window edge.

A standalone Direct3D 11 test on the same machine measured each pattern on its
own, at the same window size:

| Pattern | Cost |
| --- | --- |
| Swap chain, 3 buffers | 42.8 MB dedicated |
| Swap chain, 2 buffers | 28.9 MB dedicated |
| Window-sized 4× MSAA path target and resolve copy | +73 MB driver-mapped |
| 8 instance buffers, each rewritten every frame | +24 MB driver-mapped, +24 MB dedicated |
| Atlas uploads, 200 tiles per frame | +9 MB driver-mapped |
| 300 constant buffer updates per frame | No change |
| Maximum frame latency 1 instead of the default | No change |

Other Direct3D apps on the same machine, for scale: Windows Terminal held
10 MB of driver-mapped memory and Zed 100 MB, against MCode's 118 MB at start
before these changes.

Not measured yet: memory while real chats stream, because an isolated copy
can't start a provider CLI.
