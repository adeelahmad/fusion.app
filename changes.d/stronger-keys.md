- **Keys only from secure random numbers.** The password that locks Fusion's storage settings (`rclone.conf`) was
  made from guessable random numbers in 0.1.0 to 0.5.0, on every system. New ones come from your computer's own
  secure random source. One made before this stays until Fusion locks the file again, so if somebody may have a copy
  of Fusion's folder, change the storage passwords or tokens at the service. Backup keys always asked the secure
  source first and need no change on a Mac; now Fusion stops with a message if the source fails. The docs also say
  that the default store's copies and catalogue snapshots are readable by the service that keeps them, unless the
  store is a secure store.
