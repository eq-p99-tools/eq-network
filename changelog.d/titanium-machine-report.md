- The weekly report now uses the memory limits that match the chosen
  Windows version. All three profiles put the game window before the
  desktop. The Windows 10/11 profile reports 6.2 and keeps up to 64 bytes
  of the graphics card name. The logger keeps its XP SP2 report.
  - **Breaking:** Add `WindowsVersion::XpServicePack3` to exhaustive
    matches. Encoding caps physical memory at 1,024 MiB on XP and
    2,048 MiB on Windows 10/11. It always writes 2,048 MiB of virtual
    memory, regardless of `SysInfo::virtual_mb`.
