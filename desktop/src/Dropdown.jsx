import React from "react";
import * as Select from "@radix-ui/react-select";
export default function Dropdown({
  children,
  value,
  onChange,
  disabled,
  ...props
}) {
  return (
    <Select.Root
      value={value}
      disabled={disabled}
      onValueChange={(value) => onChange({ target: { value } })}
    >
      <Select.Trigger className="dropdown-trigger" {...props}>
        <Select.Value />
        <Select.Icon aria-hidden="true">⌄</Select.Icon>
      </Select.Trigger>
      <Select.Portal>
        <Select.Content
          className="dropdown-content"
          position="popper"
          sideOffset={6}
        >
          <Select.ScrollUpButton className="dropdown-scroll">
            ⌃
          </Select.ScrollUpButton>
          <Select.Viewport>
            {React.Children.toArray(children).map((option) => {
              const value = option.props.value || option.props.children;
              return (
                <Select.Item
                  className="dropdown-option"
                  key={value}
                  value={value}
                  data-value={value}
                >
                  <Select.ItemText>{option.props.children}</Select.ItemText>
                  <Select.ItemIndicator aria-hidden="true">
                    ✓
                  </Select.ItemIndicator>
                </Select.Item>
              );
            })}
          </Select.Viewport>
          <Select.ScrollDownButton className="dropdown-scroll">
            ⌄
          </Select.ScrollDownButton>
        </Select.Content>
      </Select.Portal>
    </Select.Root>
  );
}
