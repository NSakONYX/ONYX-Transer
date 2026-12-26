/** The identity of a device in groups that two people can compare. */
export function Fingerprint({ value }: { value: string }) {
  return (
    <code className="fingerprint" aria-label={value}>
      {(value.match(/.{1,8}/g) ?? []).map((part, index) => <span key={index} aria-hidden="true">{part}</span>)}
    </code>
  );
}
