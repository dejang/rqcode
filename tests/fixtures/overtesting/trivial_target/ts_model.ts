export class Profile {
    constructor(private id: number, private name: string) {}

    public getId(): number {
        return this.id;
    }

    public getName(): string {
        return this.name;
    }

    public setName(name: string): void {
        this.name = name;
    }

    public hasLongName(): boolean {
        return this.name.length >= 10;
    }
}

export class ValidatedAge {
    private age: number;

    // Isolated bare-bool branch without comparison, throw, or unresolved call.
    constructor(age: number, strict: boolean) {
        if (strict) {
            this.age = 0;
        } else {
            this.age = age;
        }
    }

    public getAge(): number {
        return this.age;
    }
}
