// A window's form: Enter in one of its boxes presses the window's main button (its last one), so a name typed is a name
// given. Nothing happens while that button is off.
import type {ComponentProps, FormEvent} from 'react';
import {Form} from '@react-spectrum/s2/Form';

function pressMain(e: FormEvent<HTMLFormElement>) {
  e.preventDefault();
  let form = e.currentTarget;
  let after = [...(form.closest('[role=dialog], [role=alertdialog]') ?? form.parentElement!).querySelectorAll('button')]
    .filter(b => !!(form.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) && !form.contains(b));
  let main = form.closest('[role=dialog], [role=alertdialog]') ? after.at(-1) : after[0];
  if (main && !main.disabled && main.getAttribute('aria-disabled') !== 'true') {
    main.click();
  }
}

export function EnterForm({children, ...rest}: ComponentProps<typeof Form>) {
  return (
    <Form {...rest} onSubmit={pressMain}>
      {children}
      {/* (with more than one box, a browser only sends a form that has a button to send it) */}
      <button type="submit" hidden tabIndex={-1} aria-hidden="true" />
    </Form>
  );
}
