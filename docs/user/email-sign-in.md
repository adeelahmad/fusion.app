# Sign in to email with Google or Microsoft

An app password is the quickest way to add an email account, and it's what **Capture › Email accounts** asks for first.
Some accounts don't allow one. Then you can sign in with Google or Microsoft instead.

They only let registered apps sign in, and Fusion has none of its own there. You register one once, for yourself. It's
free, and takes about ten minutes. Do this on the computer Fusion runs on, because they send your browser back to it.

Open **Capture › Email accounts › Sign in with Google or Microsoft, without an app password**.

## Google

1. Open [Google Cloud](https://console.cloud.google.com/auth/clients) and make a project.
2. Turn on the **Gmail API** for it.
3. On the consent screen, choose **External**, and add your own address as a test user.
4. Create a client of the type **Desktop app**. Copy its client id and secret into Fusion.
5. Type your email address and press **Sign in**. Google warns that it hasn't checked the app. The app is yours, so
   go on.

While the app is in **Testing**, Google signs you out every 7 days, and Fusion shows **Sign in again**. Publishing the app
stops that.

## Microsoft

1. Open [Microsoft Entra](https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade) and
   register an app for any organisation and personal Microsoft accounts.
2. Under **Authentication**, add the platform **Mobile and desktop applications** with the address
   `http://localhost/capture/email`, and allow public client flows.
3. Copy its application (client) id into Fusion. It needs no secret.
4. Type your email address and press **Sign in**.

An account from work or school may need its administrator to allow the app.

## What Fusion keeps

Fusion keeps the sign-in where it keeps your passwords. To take it back, press **Remove** in Fusion, and take the app
out of your Google or Microsoft account's connected apps.
