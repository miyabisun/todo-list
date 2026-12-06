// What the page tests (tests/page.rs) find on the page and measure there, as `todo.…` in the
// scripts they run. Every document of the page runs this first. Things are found by their role
// and their name, as a reader of the screen is told them, as the happy-dom tests
// (client/src/**/*.test.ts) find them. The roles and the names are worked out here as the
// browser does for what this page has.
window.todo = (() => {
  /** The elements that have a role without saying so. */
  const IMPLICIT = {
    button:
      "button, input[type=button], input[type=submit], input[type=reset], input[type=image]",
    link: "a[href], area[href]",
    textbox:
      "textarea, input:not([type]), input[type=text], input[type=email], input[type=tel], input[type=url]",
    checkbox: "input[type=checkbox]",
    radio: "input[type=radio]",
    list: "ul, ol",
    listitem: "ul > li, ol > li",
    dialog: "dialog",
    group: "fieldset, details",
    navigation: "nav",
    main: "main",
  };
  /** The role of `element`: the one it says, or the one it has without saying so. */
  function role(element) {
    const said = element.getAttribute("role")?.trim().split(/\s+/)[0];
    if (said) {
      return said;
    }
    return (
      Object.keys(IMPLICIT).find((one) => element.matches(IMPLICIT[one])) ?? ""
    );
  }
  /** Whether `element` is out of what a reader of the screen is told. */
  const hidden = (element) =>
    !element.checkVisibility({ visibilityProperty: true }) ||
    element.closest("[aria-hidden=true]") !== null;
  const flat = (text) => text.replace(/\s+/g, " ").trim();
  /** The roles whose name is what they hold. */
  const FROM_CONTENT = new Set(["button", "link", "radio", "checkbox"]);
  /** The text `node` gives the name of what holds it. */
  function held(node) {
    if (node.nodeType === Node.TEXT_NODE) {
      return node.textContent;
    }
    if (node.nodeType !== Node.ELEMENT_NODE || hidden(node)) {
      return "";
    }
    const label = node.getAttribute("aria-label")?.trim();
    if (label) {
      return label;
    }
    const inline = getComputedStyle(node).display.startsWith("inline");
    const inner = [...node.childNodes].map(held).join("");
    return inline ? inner : ` ${inner} `;
  }
  /** The name of `element`, as a reader of the screen is told it. */
  function name(element) {
    const label = element.getAttribute("aria-label")?.trim();
    if (label) {
      return flat(label);
    }
    if (element.labels?.length) {
      return flat([...element.labels].map(held).join(" "));
    }
    if (FROM_CONTENT.has(role(element))) {
      const inner = flat([...element.childNodes].map(held).join(""));
      if (inner) {
        return inner;
      }
    }
    return flat(element.getAttribute("title") ?? "");
  }
  /** Whether `text` is `wanted`: a string, whole, or a RegExp. */
  const matches = (text, wanted) =>
    wanted instanceof RegExp ? wanted.test(text) : text === wanted;
  /** Every element with `role` and `name` in `within`, that a reader of the screen is told of. */
  function all(role_, wanted, within = document.body) {
    const may = `[role~="${role_}"]${IMPLICIT[role_] ? `, ${IMPLICIT[role_]}` : ""}`;
    return [within, ...within.querySelectorAll(may)].filter(
      (element) =>
        element.matches(may) &&
        role(element) === role_ &&
        !hidden(element) &&
        (wanted === undefined || matches(name(element), wanted)),
    );
  }
  /** The one element with `role` and `name` in `within`: null while there is none. */
  function one(role_, wanted, within) {
    const found = all(role_, wanted, within);
    if (found.length > 1) {
      throw new Error(`${found.length} elements are ${role_} ${wanted}`);
    }
    return found[0] ?? null;
  }
  const words = (element) => flat(element.textContent);
  /** The one innermost element that shows and whose text is `wanted`: null while there is none. */
  function text(wanted) {
    const found = [...document.body.querySelectorAll("*")].filter(
      (element) =>
        matches(words(element), wanted) &&
        ![...element.children].some((child) => matches(words(child), wanted)) &&
        element.checkVisibility(),
    );
    if (found.length > 1) {
      throw new Error(`${found.length} elements say ${wanted}`);
    }
    return found[0] ?? null;
  }
  /** The box of `element` in the window, as [x, y, width, height]. */
  function box(element) {
    const { x, y, width, height } = element.getBoundingClientRect();
    return [x, y, width, height];
  }

  return {
    role,
    name,
    all,
    one,
    text,
    box,
    /** What the list of the page is in: "loading", "empty", "error" or "success". */
    state: () => document.querySelector("[data-state]")?.dataset.state ?? null,
    /** The items of the list of open items. */
    items: () => [...document.querySelectorAll("[data-state] > .todos > li")],
    field: () => one("textbox", "新しい ToDo"),
  };
})();
