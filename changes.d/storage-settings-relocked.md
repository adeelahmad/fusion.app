- **Old storage settings are locked again with a strong password.** Fusion 0.1.0 to 0.5.0 locked `rclone.conf` with a
  password that could be guessed. Fusion now finds such a file as it starts, locks it with a new password and checks
  that it opens before the old file goes; stopped halfway, it finishes the next time. Copies of the old file somewhere
  else (a shared or lost drive, Time Machine, a computer you added as a node) stay weakly locked. If somebody else may
  have one, change those storage passwords at each service. Adding a node no longer sends it an encrypted
  `rclone.conf`, which it could never open.
