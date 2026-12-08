import { describe, expect, it } from "vitest";

import {
  dueLabel,
  localDate,
  newTodoFields,
  remindAtLabel,
  safeUrl,
} from "./todo";

describe("dueLabel", () => {
  const today = "2026-09-26";

  it("names today and tomorrow", () => {
    expect(dueLabel("2026-09-26", today)).toEqual({
      text: "今日まで",
      overdue: false,
    });
    expect(dueLabel("2026-09-27", today)).toEqual({
      text: "明日まで",
      overdue: false,
    });
  });

  it("shows month and day this year and the year otherwise", () => {
    expect(dueLabel("2026-10-03", today)).toEqual({
      text: "10/3まで",
      overdue: false,
    });
    expect(dueLabel("2027-01-05", today)).toEqual({
      text: "2027/1/5まで",
      overdue: false,
    });
  });

  it("marks past dates as overdue in words, not only color", () => {
    expect(dueLabel("2026-09-25", today)).toEqual({
      text: "期限切れ 9/25",
      overdue: true,
    });
    expect(dueLabel("2025-12-31", today)).toEqual({
      text: "期限切れ 2025/12/31",
      overdue: true,
    });
  });

  it("counts tomorrow across month and year ends", () => {
    expect(dueLabel("2026-10-01", "2026-09-30").text).toBe("明日まで");
    expect(dueLabel("2027-01-01", "2026-12-31").text).toBe("明日まで");
  });
});

describe("remindAtLabel", () => {
  const today = "2026-09-26";

  it("names today and tomorrow with time", () => {
    expect(remindAtLabel("2026-09-26T12:00", today)).toBe("通知: 今日 12:00");
    expect(remindAtLabel("2026-09-27T08:30", today)).toBe("通知: 明日 08:30");
  });

  it("shows month and day this year and the year otherwise", () => {
    expect(remindAtLabel("2026-10-03T19:45", today)).toBe("通知: 10/3 19:45");
    expect(remindAtLabel("2027-01-05T09:00", today)).toBe(
      "通知: 2027/1/5 09:00",
    );
  });

  it("counts tomorrow across month and year ends", () => {
    expect(remindAtLabel("2026-10-01T10:00", "2026-09-30")).toBe(
      "通知: 明日 10:00",
    );
    expect(remindAtLabel("2027-01-01T00:00", "2026-12-31")).toBe(
      "通知: 明日 00:00",
    );
  });
});

describe("localDate", () => {
  it("formats the local calendar day", () => {
    expect(localDate(new Date(2026, 0, 5, 23, 59))).toBe("2026-01-05");
  });
});

describe("safeUrl", () => {
  it("keeps only http and https links", () => {
    expect(safeUrl("https://example.com/a")).toBe("https://example.com/a");
    expect(safeUrl("HTTP://example.com")).toBe("HTTP://example.com");
    for (const url of [null, "", "javascript:alert(1)", "//example.com"]) {
      expect(safeUrl(url)).toBeNull();
    }
  });
});

describe("newTodoFields", () => {
  it("trims the title and omits blank optional fields", () => {
    expect(
      newTodoFields({
        title: "  架空の用事 ",
        url: " ",
        due: "",
        remind_at: " ",
        body: "",
      }),
    ).toEqual({ title: "架空の用事" });
  });

  it("sends filled optional fields", () => {
    expect(
      newTodoFields({
        title: "t",
        url: " https://example.com ",
        due: "2026-10-01",
        remind_at: "2026-10-01T12:00",
        body: "memo\n",
      }),
    ).toEqual({
      title: "t",
      url: "https://example.com",
      due: "2026-10-01",
      remind_at: "2026-10-01T12:00",
      body: "memo\n",
    });
  });
});
