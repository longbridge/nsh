// A case of the API's test suite (docs/dev/compatibility.md): `Form`,
// `Field` and its parts, `Fieldset` and `FormSubmit` of `nsh/base`. The
// field names its input "Email" and is described by its description until
// a submit shows its error; the submit then reports the field's name and
// the input is invalid, described by the error. Typed valid, the next
// submit reports the values by name, without the disabled fieldset's.
import { Text, View, signal } from "nsh";
import {
  Field,
  FieldControl,
  FieldDescription,
  FieldError,
  FieldLabel,
  Fieldset,
  Form,
  FormSubmit,
  Input,
} from "nsh/base";

export default function App() {
  const email = signal("");
  const outcome = signal("none");
  const check = () => (email() && !email().includes("@") ? "Not an email" : null);
  return (
    <View style={{ flex: 1, paddingTop: 20, gap: 4 }}>
      <Form
        validationMode="onSubmit"
        accessibilityLabel="Sign up"
        onSubmit={(e) => outcome.set(JSON.stringify(e.values))}
        onInvalid={(e) => outcome.set(`invalid ${e.names.join(",")}`)}
      >
        <Field
          name="email"
          label="Email"
          value={email()}
          required
          requiredMessage="Email is required"
          error={check()}
        >
          <FieldLabel>
            <Text>Email</Text>
          </FieldLabel>
          <FieldControl>
            <Input testID="email" value={email()} onChange={(e) => email.set(e.value)} style={{ height: 30 }} />
          </FieldControl>
          <FieldDescription>
            <Text>We never share it.</Text>
          </FieldDescription>
          <FieldError />
        </Field>
        <Fieldset disabled accessibilityLabel="Address">
          <Field name="city" label="City" value="Lisbon" required validationMode="onChange">
            <FieldControl>
              <Input testID="city" value="Lisbon" style={{ height: 30 }} />
            </FieldControl>
          </Field>
        </Fieldset>
        <FormSubmit testID="save" style={{ height: 30 }}>
          Save
        </FormSubmit>
      </Form>
      <Text>{`Outcome: ${outcome()}`}</Text>
    </View>
  );
}
