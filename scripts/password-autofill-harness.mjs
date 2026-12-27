// Runs a generated password autofill script against a fake login form.
// Usage: node scripts/password-autofill-harness.mjs <script file> <protocol> <hostname>

import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const [scriptPath, protocol, hostname] = process.argv.slice(2);
const script = readFileSync(scriptPath, 'utf8');

function HTMLInputElement() {}
Object.defineProperty(HTMLInputElement.prototype, 'value', {
  configurable: true,
  get() {
    return this._value || '';
  },
  set(value) {
    this._value = String(value);
  },
});
function Event() {}

function makeInput(type) {
  const input = new HTMLInputElement();
  input.type = type;
  input.disabled = false;
  input.readOnly = false;
  input.offsetWidth = 120;
  input.offsetHeight = 24;
  input.getClientRects = () => [{ width: 120, height: 24 }];
  input.dispatchEvent = () => true;
  return input;
}

const user = makeInput('email');
const pass = makeInput('password');
pass.form = { querySelectorAll: () => [user, pass] };

const document = {
  querySelectorAll: (selector) => (/password/i.test(selector) ? [pass] : []),
  addEventListener: () => {},
};
const location = { protocol, hostname, href: `${protocol}//${hostname}/login` };
const sandbox = {
  HTMLInputElement,
  Event,
  document,
  location,
  setTimeout: (fn) => fn(),
  console,
};
vm.runInNewContext(script, sandbox, { timeout: 1000 });
console.log(JSON.stringify({ username: user.value, password: pass.value }));
