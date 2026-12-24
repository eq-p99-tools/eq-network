- The host chooses which Windows its weekly machine report names:
  `sysinfo::SysInfo` has a `windows` field, a `sysinfo::WindowsVersion`.
  `SysInfo::default()` still says Windows XP Service Pack 2, so a host that
  fills the rest from the default reports what it did before; `Windows11`
  goes out as version 10.0 with no service pack.
  - **Breaking:** a `SysInfo` written out field by field needs `windows`.
