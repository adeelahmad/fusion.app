# Sign in with your password manager

A routine that opens a site or an app often has to sign in first. Fusion can use the password manager you already have for
that. It keeps no passwords of its own: it asks your manager for one login, types it where it belongs, and forgets it.

To use one, [record a task](train-your-own-agent.md) that signs in. Fusion leaves the password out of the steps; press **Use a saved login**
on that step and pick the login.

| Manager | How it connects |
|---|---|
| KeePass, KeePassXC, Strongbox, KeePassDX | Its `.kdbx` file, which Fusion only reads |
| Bitwarden, Vaultwarden | Bitwarden's own program, [`bw`](https://bitwarden.com/help/cli/), signed in once by you |
| 1Password | 1Password's own program, [`op`](https://developer.1password.com/docs/cli/get-started/), unlocked in the 1Password app |

Apple Passwords and the passwords saved in a browser can't be connected. They give other apps no way to ask for a login. In both you
can export your logins and bring them into one of the managers above. Delete the exported file afterwards: anybody can read it.

## Connect one

1. Open **Settings › Passwords**.
2. Press **Connect** beside KeePass file, Bitwarden or 1Password. Fusion fills in the file or program it found. Check that it's yours.
3. Type the master password and press **Unlock**. 1Password asks in its own app instead.

**Look up a login** shows the names, user names and sites Fusion can see. It never shows a password.

## When something signs in

The first time a routine needs a login, Fusion asks you, with the routine's name, the login and the site or app:

- **This time**: for this run only;
- **Always for** the routine: this login, in this place, for this routine. You can take it back under **May sign in without asking**;
- **No**: the routine stops there.

If the manager is locked, Fusion asks you to unlock it first. A login that your manager asks the
master password for each time is left to you.

## Asking in words

Tell the assistant or Chats *which login do I have for the bakery's site?* or *lock my passwords*. Fusion asks before it looks, as for
anything outside its own data. The answer has the login's name and site, and a pointer such as `login:keepass-1/abc` that a step can
hold. It never has a password, and no user name either: you see that on the question Fusion asks when the login is used.

An AI app over MCP can do the same with Fusion's own token (`find_login`, `lock_logins`). An app that signed in on its own can't.

## What keeps it safe

- **Only where it belongs.** A web login goes to the site saved with it, over https. `yourbank.com` isn't `yourbank.com.example.net`.
  Fusion checks the place again right before it types.
- **Nothing is kept.** No password, master password or one-time code is in Fusion's files, logs, backups or messages, and none goes on the clipboard.
- **No AI sees one.** Chats, the assistant and AI apps can point to a login. None can read a password, unlock a manager or say yes for you.
- **Only on this computer.** The page doesn't work through the tunnel, or from a phone or another computer.
- **It locks by itself:** after 15 minutes unused (you can change that), when the computer sleeps, when you pause Fusion and when it
  closes. **Lock now** does it at once. It doesn't lock with your screen yet, so press **Lock now** or keep the time short if others use your computer.
- **Wrong master passwords** are slowed down after three.
- **You can look back.** **Used lately** lists each use: when, by what, which login and where.

Your logins are locked by your manager, not by Fusion. For a KeePass file that's AES-256 or ChaCha20, with a key made from
your master password by Argon2. A long master password matters most.

While a manager is unlocked, a program that can already read Fusion's memory on your computer could read it too. That's so for
every password manager.

## Remove one

Press **Remove** beside it. Fusion forgets it, and who was allowed to use it. Your file and your account stay as they are.
