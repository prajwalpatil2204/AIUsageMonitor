import { describe, it, expect, afterEach, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { NumberField } from "./ui";

afterEach(cleanup);

describe("NumberField", () => {
  it("allows clearing while typing and commits a rounded integer on blur", () => {
    const onChange = vi.fn();
    render(<NumberField label="Cooldown" value={10} onChange={onChange} min={1} max={1440} suffix="minutes" />);
    const input = screen.getByLabelText(/Cooldown/) as HTMLInputElement;

    fireEvent.change(input, { target: { value: "" } });
    expect(input.value).toBe("");
    expect(onChange).not.toHaveBeenCalled();

    // A decimal is rounded to an integer because step is undefined.
    fireEvent.change(input, { target: { value: "2.7" } });
    expect(input.value).toBe("2.7");
    expect(onChange).not.toHaveBeenCalled();

    fireEvent.blur(input);
    expect(onChange).toHaveBeenCalledWith(3);
    expect(input.value).toBe("3");
  });

  it("clamps to min and max on blur after rounding", () => {
    const onChange = vi.fn();
    render(<NumberField label="Cooldown" value={30} onChange={onChange} min={1} max={60} />);
    const input = screen.getByLabelText(/Cooldown/) as HTMLInputElement;

    // Rounds to 0, then clamps up to the minimum of 1.
    fireEvent.change(input, { target: { value: "0.4" } });
    fireEvent.blur(input);
    expect(onChange).toHaveBeenLastCalledWith(1);
    expect(input.value).toBe("1");

    // Rounds to 61, then clamps down to the maximum of 60.
    fireEvent.change(input, { target: { value: "60.6" } });
    fireEvent.blur(input);
    expect(onChange).toHaveBeenLastCalledWith(60);
    expect(input.value).toBe("60");
  });

  it("keeps fractional values when a fractional step is configured", () => {
    const onChange = vi.fn();
    render(<NumberField label="Opacity" value={0.5} onChange={onChange} step={0.1} min={0} max={1} />);
    const input = screen.getByLabelText(/Opacity/) as HTMLInputElement;

    fireEvent.change(input, { target: { value: "0.35" } });
    fireEvent.blur(input);
    expect(onChange).toHaveBeenCalledWith(0.35);
  });

  it("commits on Enter and reverts empty input on blur", () => {
    const onChange = vi.fn();
    render(<NumberField label="Cooldown" value={15} onChange={onChange} min={1} max={60} />);
    const input = screen.getByLabelText(/Cooldown/) as HTMLInputElement;

    fireEvent.change(input, { target: { value: "45" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onChange).toHaveBeenCalledWith(45);
    expect(input.value).toBe("45");

    // An empty value does not become 0; the previous value is restored.
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.blur(input);
    expect(input.value).toBe("15");
    expect(onChange).toHaveBeenCalledTimes(1);
  });
});
